//! The fake backends the window tests point the app at, and what a test reads of the requests
//! they received: wiremock servers that answer at once, and servers over raw sockets that hold
//! an answer back until the test releases it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::{Notify, watch};
use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(crate) const MOCK_MODEL: &str = "mock-model";
pub(crate) const MOCK_CONTEXT_SIZE: usize = 4096;

/// Starts the mock on a runtime the test owns: wiremock needs a tokio reactor, which GPUI's test
/// executor does not provide. The runtime must outlive the test so the server keeps serving.
pub(crate) fn start_mock_backend(runtime: &Runtime) -> MockServer {
    runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": MOCK_MODEL }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "default_generation_settings": { "n_ctx": MOCK_CONTEXT_SIZE }
            })))
            .mount(&server)
            .await;
        server
    })
}

pub(crate) fn mock_backend_url(server: &MockServer) -> String {
    format!("{}/v1", server.uri())
}

pub(crate) fn mock_models(runtime: &Runtime, server: &MockServer, response: ResponseTemplate) {
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(response)
            .mount(server),
    );
}

pub(crate) fn sse_line(token: &str) -> String {
    format!("data: {}\n\n", json!({ "choices": [{ "text": token }] }))
}

pub(crate) fn sse_body(tokens: &[&str]) -> String {
    let mut body: String = tokens.iter().map(|token| sse_line(token)).collect();
    body.push_str(STREAM_DONE);
    body
}

/// A streamed completion served over a raw socket, because the mock server answers a request in
/// one piece. Each phase of the body is written when the test calls [`ScriptedStream::release`]
/// (the first as soon as the request arrives), so a test can look at the view between parts.
pub(crate) struct ScriptedStream {
    pub(crate) api_url: String,
    next_phase: Arc<Notify>,
    client_left: Arc<AtomicBool>,
    following_prompt: Arc<std::sync::Mutex<Option<String>>>,
}

const STREAM_DONE: &str = "data: [DONE]\n\n";

impl ScriptedStream {
    pub(crate) fn start(runtime: &Runtime, phases: Vec<Vec<String>>) -> Self {
        Self::ending_with(runtime, phases, STREAM_DONE)
    }

    /// A stream that ends with an error of the server in place of the end of the reply.
    pub(crate) fn failing(runtime: &Runtime, phases: Vec<Vec<String>>) -> Self {
        Self::ending_with(
            runtime,
            phases,
            "data: {\"error\":{\"message\":\"Model disconnected\"}}\n\n",
        )
    }

    fn ending_with(runtime: &Runtime, phases: Vec<Vec<String>>, ending: &'static str) -> Self {
        let next_phase = Arc::new(Notify::new());
        let client_left = Arc::new(AtomicBool::new(false));
        let following_prompt = Arc::new(std::sync::Mutex::new(None));
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        runtime.spawn(Self::serve(
            listener,
            phases,
            ending,
            next_phase.clone(),
            client_left.clone(),
            following_prompt.clone(),
        ));
        Self {
            api_url,
            next_phase,
            client_left,
            following_prompt,
        }
    }

    async fn serve(
        listener: TcpListener,
        phases: Vec<Vec<String>>,
        ending: &'static str,
        next_phase: Arc<Notify>,
        client_left: Arc<AtomicBool>,
        following_prompt: Arc<std::sync::Mutex<Option<String>>>,
    ) {
        let (mut socket, _) = accept_completion(&listener).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        socket
            .write_all(head.as_bytes())
            .await
            .expect("head is written");
        let (mut reader, mut writer) = socket.into_split();
        let disconnected = async move {
            let mut buffer = [0u8; 64];
            while reader.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
        };
        let writing = async {
            for (index, phase) in phases.iter().enumerate() {
                if index > 0 {
                    next_phase.notified().await;
                }
                for token in phase {
                    let chunk = sse_line(token);
                    let framed = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                    writer
                        .write_all(framed.as_bytes())
                        .await
                        .expect("chunk is written");
                }
            }
            next_phase.notified().await;
            let framed = format!("{:x}\r\n{ending}\r\n0\r\n\r\n", ending.len());
            writer
                .write_all(framed.as_bytes())
                .await
                .expect("end is written");
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = disconnected => client_left.store(true, Ordering::SeqCst),
            () = writing => {}
        }
        // The request that takes over from a stopped one is recorded and left unanswered.
        let (mut socket, mut request) = accept_completion(&listener).await;
        let prompt = read_prompt(&mut socket, &mut request).await;
        *following_prompt.lock().expect("the prompt is not poisoned") = Some(prompt);
        std::future::pending::<()>().await;
    }

    /// The prompt of the request that followed the one the client left, once it has arrived.
    pub(crate) fn following_prompt(&self) -> Option<String> {
        self.following_prompt
            .lock()
            .expect("the prompt is not poisoned")
            .clone()
    }

    /// Lets the server write its next phase, or end the body once every phase is written.
    pub(crate) fn release(&self) {
        self.next_phase.notify_one();
    }

    pub(crate) fn client_left(&self) -> bool {
        self.client_left.load(Ordering::SeqCst)
    }
}

/// Streamed completions served over a raw socket one request after another, as a group's turn
/// chain asks for them. Each reply's text is written as soon as its request arrives, and the
/// reply ends when the test calls [`ScriptedReplies::release`]; a request after the last reply
/// is counted and left unanswered.
pub(crate) struct ScriptedReplies {
    pub(crate) api_url: String,
    release: Arc<Notify>,
    requests: Arc<AtomicUsize>,
}

impl ScriptedReplies {
    pub(crate) fn start(runtime: &Runtime, replies: &[&str]) -> Self {
        let release = Arc::new(Notify::new());
        let requests = Arc::new(AtomicUsize::new(0));
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let replies = replies.iter().map(|reply| (*reply).to_owned()).collect();
        runtime.spawn(Self::serve(
            listener,
            replies,
            release.clone(),
            requests.clone(),
        ));
        Self {
            api_url,
            release,
            requests,
        }
    }

    async fn serve(
        listener: TcpListener,
        replies: Vec<String>,
        release: Arc<Notify>,
        requests: Arc<AtomicUsize>,
    ) {
        for reply in replies {
            let (socket, _) = accept_completion(&listener).await;
            requests.fetch_add(1, Ordering::SeqCst);
            // A closed connection makes the client ask for the next reply on a new one.
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                        transfer-encoding: chunked\r\nconnection: close\r\n\r\n";
            let (mut reader, mut writer) = socket.into_split();
            let chunk = sse_line(&reply);
            let written = format!("{head}{:x}\r\n{chunk}\r\n", chunk.len());
            writer
                .write_all(written.as_bytes())
                .await
                .expect("the reply is written");
            let disconnected = async move {
                let mut buffer = [0u8; 64];
                while reader.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
            };
            tokio::select! {
                () = disconnected => {}
                () = release.notified() => {
                    let framed =
                        format!("{:x}\r\n{STREAM_DONE}\r\n0\r\n\r\n", STREAM_DONE.len());
                    writer
                        .write_all(framed.as_bytes())
                        .await
                        .expect("the end is written");
                }
            }
        }
        let mut unanswered = Vec::new();
        loop {
            let (socket, _) = accept_completion(&listener).await;
            requests.fetch_add(1, Ordering::SeqCst);
            unanswered.push(socket);
        }
    }

    /// Ends the reply being written.
    pub(crate) fn release(&self) {
        self.release.notify_one();
    }

    /// How many completion requests have arrived.
    pub(crate) fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

/// The connection that asks for a completion. Anything else, such as the app's probes, is
/// told there is no such endpoint.
async fn accept_completion(listener: &TcpListener) -> (TcpStream, Vec<u8>) {
    loop {
        let (mut socket, _) = listener.accept().await.expect("client connects");
        let mut buffer = [0u8; 4096];
        let mut request = Vec::new();
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut buffer).await.expect("request is read");
            assert!(read > 0, "a request ended before its head did");
            request.extend_from_slice(&buffer[..read]);
        }
        if request.starts_with(b"POST /v1/completions ") {
            return (socket, request);
        }
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await
            .expect("the refusal is written");
    }
}

/// Reads the rest of `request`, whose head is complete, and returns the prompt in its body.
async fn read_prompt(socket: &mut TcpStream, request: &mut Vec<u8>) -> String {
    loop {
        let head = request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("the head is complete");
        if let Ok(body) = serde_json::from_slice::<serde_json::Value>(&request[head + 4..]) {
            return body["prompt"]
                .as_str()
                .expect("the prompt is text")
                .to_owned();
        }
        let mut buffer = [0u8; 4096];
        let read = socket.read(&mut buffer).await.expect("the body is read");
        assert!(read > 0, "a request ended before its body did");
        request.extend_from_slice(&buffer[..read]);
    }
}

/// A summary endpoint, for `[summarization] api_url`, that holds every request until
/// [`HeldSummaries::release`] and then answers each with [`SUMMARY`], so a test acts while
/// condensing waits on its summary instead of racing a delay.
pub(crate) struct HeldSummaries {
    pub(crate) api_url: String,
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
    released: watch::Sender<bool>,
}

impl HeldSummaries {
    pub(crate) fn start(runtime: &Runtime) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (released, waiting) = watch::channel(false);
        runtime.spawn(Self::serve(listener, prompts.clone(), waiting));
        Self {
            api_url,
            prompts,
            released,
        }
    }

    async fn serve(
        listener: TcpListener,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
        released: watch::Receiver<bool>,
    ) {
        loop {
            let (mut socket, mut request) = accept_completion(&listener).await;
            let prompts = prompts.clone();
            let mut released = released.clone();
            tokio::spawn(async move {
                let prompt = read_prompt(&mut socket, &mut request).await;
                prompts
                    .lock()
                    .expect("the prompts are not poisoned")
                    .push(prompt);
                if released.wait_for(|released| *released).await.is_err() {
                    // The test ended without releasing it.
                    return;
                }
                let body = json!({ "choices": [{ "text": SUMMARY }] }).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                // A condensing that was cancelled has closed the connection already, and that is
                // what the test checks instead.
                socket.write_all(response.as_bytes()).await.ok();
            });
        }
    }

    /// The prompts of the summary requests received so far, oldest first.
    pub(crate) fn prompts(&self) -> Vec<String> {
        self.prompts
            .lock()
            .expect("the prompts are not poisoned")
            .clone()
    }

    /// Answers every request held so far, and every later one at once.
    pub(crate) fn release(&self) {
        self.released.send_replace(true);
    }
}

/// Passes requests on to a mock server and holds its replies to some of them until
/// [`HeldReplies::release`], so a test acts while a request waits instead of racing a delay. The
/// mock server records a held request as it arrives, and every other request is answered
/// meanwhile.
pub(crate) struct HeldReplies {
    pub(crate) api_url: String,
    released: watch::Sender<bool>,
    abandoned: Arc<AtomicBool>,
}

impl HeldReplies {
    /// `holds` picks the requests whose replies are held from their whole text, head and body.
    pub(crate) fn start(
        runtime: &Runtime,
        server: &MockServer,
        holds: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let (released, waiting) = watch::channel(false);
        let server = *server.address();
        let holds = Arc::new(holds);
        let abandoned = Arc::new(AtomicBool::new(false));
        let gave_up = abandoned.clone();
        runtime.spawn(async move {
            loop {
                let (client, _) = listener.accept().await.expect("client connects");
                let (holds, released) = (holds.clone(), waiting.clone());
                let gave_up = gave_up.clone();
                tokio::spawn(async move {
                    // A client that gives up on its request closes the connection at any point,
                    // and some tests make it do so.
                    Self::pass_on(client, server, &*holds, released, &gave_up)
                        .await
                        .ok();
                });
            }
        });
        Self {
            api_url,
            released,
            abandoned,
        }
    }

    /// Answers the one request of `client`'s connection with the reply of `server`.
    async fn pass_on(
        mut client: TcpStream,
        server: SocketAddr,
        holds: &(impl Fn(&str) -> bool + Sync),
        mut released: watch::Receiver<bool>,
        abandoned: &AtomicBool,
    ) -> std::io::Result<()> {
        let request = read_request(&mut client).await?;
        // Asking for the connection to be closed makes the end of the reply its end, and the
        // reply says the same to the client.
        let (first_line, rest) = request.split_once("\r\n").expect("the head has lines");
        let mut upstream = TcpStream::connect(server).await?;
        upstream
            .write_all(format!("{first_line}\r\nconnection: close\r\n{rest}").as_bytes())
            .await?;
        let mut reply = Vec::new();
        upstream.read_to_end(&mut reply).await?;
        if holds(&request) {
            let mut closed = [0];
            tokio::select! {
                // A client that left before the release counts as gone, even if both are seen at
                // once.
                biased;
                // The client sends nothing after its one request, so a read ends as it leaves.
                _ = client.read(&mut closed) => {
                    abandoned.store(true, Ordering::SeqCst);
                    return Ok(());
                }
                outcome = released.wait_for(|released| *released) => {
                    if outcome.is_err() {
                        // The test ended without releasing it.
                        return Ok(());
                    }
                }
            }
        }
        client.write_all(&reply).await
    }

    /// Whether a client gave up on a request while its reply was held, as one with a timeout does
    /// on a machine slow enough.
    pub(crate) fn abandoned(&self) -> bool {
        self.abandoned.load(Ordering::SeqCst)
    }

    /// Passes on every reply held so far, and every later one at once.
    pub(crate) fn release(&self) {
        self.released.send_replace(true);
    }
}

/// Reads one request, whose body is as long as its head says.
async fn read_request(client: &mut TcpStream) -> std::io::Result<String> {
    let mut request = Vec::new();
    loop {
        if client.read_buf(&mut request).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let Some(head) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let body = String::from_utf8_lossy(&request[..head])
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, length)| {
                length.trim().parse().expect("the length is a number")
            });
        if request.len() >= head + 4 + body {
            return Ok(String::from_utf8(request).expect("the request is text"));
        }
    }
}

pub(crate) fn phase(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|token| (*token).to_owned()).collect()
}

pub(crate) fn mount_completions(
    runtime: &Runtime,
    server: &MockServer,
    response: ResponseTemplate,
) {
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(response)
            .mount(server),
    );
}

pub(crate) fn models_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": MOCK_MODEL }] }))
}

/// The word the mock tokenizer counts, so that a count says which words a prompt held, however
/// the instruct preset wraps them.
pub(crate) const COUNTED_WORD: &str = "zebra";
pub(crate) const PROBED_CONTEXT_SIZE: usize = 8192;

/// A server that reports a model, a context of `context_size` tokens, and a tokenizer that finds
/// one token for each [`COUNTED_WORD`] plus `base_tokens`.
pub(crate) fn probed_server(
    runtime: &Runtime,
    context_size: usize,
    base_tokens: usize,
) -> MockServer {
    let server = runtime.block_on(MockServer::start());
    mock_models(runtime, &server, models_response());
    mock_props_and_tokenizer(runtime, &server, context_size, base_tokens);
    server
}

pub(crate) fn mock_props_and_tokenizer(
    runtime: &Runtime,
    server: &MockServer,
    context_size: usize,
    base_tokens: usize,
) {
    runtime.block_on(async {
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "default_generation_settings": { "n_ctx": context_size }
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(move |request: &wiremock::Request| counted_words(request, base_tokens))
            .mount(server)
            .await;
    });
}

pub(crate) fn counted_words(request: &wiremock::Request, base_tokens: usize) -> ResponseTemplate {
    let body: serde_json::Value = request.body_json().expect("tokenize request is JSON");
    let words = body["content"]
        .as_str()
        .expect("tokenize request has content")
        .matches(COUNTED_WORD)
        .count();
    ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; base_tokens + words] }))
}

pub(crate) fn completion_prompts(runtime: &Runtime, server: &MockServer) -> Vec<String> {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).expect("the request body is JSON");
            body["prompt"]
                .as_str()
                .expect("the prompt is text")
                .to_owned()
        })
        .collect()
}

pub(crate) fn chat_server(runtime: &Runtime) -> MockServer {
    let server = start_mock_backend(runtime);
    mount_completions(
        runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    server
}

/// Serves one streamed reply per completions request, in the order given.
pub(crate) fn mount_replies(runtime: &Runtime, server: &MockServer, replies: &[&str]) {
    for reply in replies {
        runtime.block_on(
            Mock::given(method("POST"))
                .and(path("/v1/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&[reply])))
                .up_to_n_times(1)
                .mount(server),
        );
    }
}

pub(crate) fn completion_temperatures(runtime: &Runtime, server: &MockServer) -> Vec<f64> {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).expect("the request body is JSON");
            body["temperature"]
                .as_f64()
                .expect("the temperature is a number")
        })
        .collect()
}

/// What every tokenize request counts besides the words, so a count by the server tokenizer can
/// never be mistaken for the character estimate.
pub(crate) const BASE_TOKENS: usize = 7;
pub(crate) const SUMMARY: &str = "They greeted each other and talked at length.";

/// A backend that streams `reply` to every chat request and has no summary endpoint yet.
pub(crate) fn streaming_backend(runtime: &Runtime, reply: &str) -> MockServer {
    let server = start_mock_backend(runtime);
    stream_replies(runtime, &server, reply);
    server
}

/// Streams `reply` to every chat request `server` receives.
pub(crate) fn stream_replies(runtime: &Runtime, server: &MockServer, reply: &str) {
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(body_partial_json(json!({ "stream": true })))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&[reply])))
            .mount(server),
    );
}

/// Answers summary requests with `response`, at most `times` times when given.
pub(crate) fn summaries(
    runtime: &Runtime,
    server: &MockServer,
    response: ResponseTemplate,
    times: Option<u64>,
) {
    let mock = Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .and(body_partial_json(json!({ "stream": false })))
        .respond_with(response);
    let mock = match times {
        Some(times) => mock.up_to_n_times(times),
        None => mock,
    };
    runtime.block_on(mock.mount(server));
}

/// The line a file summary request opens with, before the file's text.
pub(crate) const FILE_REQUEST_START: &str = "--- FILE ---";

/// The prompts of the conversation summary requests the server received, oldest first.
pub(crate) fn conversation_prompts(runtime: &Runtime, server: &MockServer) -> Vec<String> {
    prompts(runtime, server, false)
        .into_iter()
        .filter(|prompt| !prompt.starts_with(FILE_REQUEST_START))
        .collect()
}

pub(crate) fn summary_reply() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "choices": [{ "text": SUMMARY }] }))
}

/// The prompts of the requests the server received that ask for `stream`ed text, oldest first.
pub(crate) fn prompts(runtime: &Runtime, server: &MockServer, stream: bool) -> Vec<String> {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .filter_map(|request| {
            let body: Value = request.body_json().expect("the request is JSON");
            (body["stream"].as_bool() == Some(stream))
                .then(|| body["prompt"].as_str().expect("a prompt").to_owned())
        })
        .collect()
}

/// Answers file summary requests with `response`, at most `times` times when given, ahead of
/// other non-streamed completions.
pub(crate) fn file_summaries(
    runtime: &Runtime,
    server: &MockServer,
    response: ResponseTemplate,
    times: Option<u64>,
) {
    let mock = Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .and(body_partial_json(json!({ "stream": false })))
        .and(body_string_contains(FILE_REQUEST_START))
        .respond_with(response)
        .with_priority(1);
    let mock = match times {
        Some(times) => mock.up_to_n_times(times),
        None => mock,
    };
    runtime.block_on(mock.mount(server));
}

pub(crate) fn file_summary_reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "choices": [{ "text": text }] }))
}
