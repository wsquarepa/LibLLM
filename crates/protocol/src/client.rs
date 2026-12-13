//! HTTP client for the llama.cpp completions API with streaming support.

use std::io;
use std::time::Instant;

use crate::error::{ApiError, Result};
use crate::redact::shown_url;
use futures_util::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, Stream, TryStreamExt, stream,
};
use reqwest::header::{
    AUTHORIZATION, HeaderName, HeaderValue, InvalidHeaderName, InvalidHeaderValue,
};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;

use adamantine_core::config::Auth;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::{error_chain, truncate_bytes_with_ellipsis};

/// Maximum accepted body size for `GET /props`. Real props payloads are a few KB;
/// 1 MiB bounds hostile servers while remaining well above legitimate templates.
const MAX_PROPS_BODY_BYTES: usize = 1_048_576;

/// How much of a non-2xx response body is read into [`ApiError::HttpStatus`].
const MAX_ERROR_BODY_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("invalid header name: {0}")]
    InvalidHeaderName(InvalidHeaderName),
    #[error("invalid header value: {0}")]
    InvalidHeaderValue(InvalidHeaderValue),
}

/// Applies the configured authentication to an outbound request builder.
///
/// Returns an error for a `Header` name or value, or a `Bearer` token, that HTTP does not allow.
/// Settings refuse only a non-empty invalid name, so an empty name or an invalid value is refused
/// here.
pub fn apply_auth(
    auth: &Auth,
    req: reqwest::RequestBuilder,
) -> std::result::Result<reqwest::RequestBuilder, AuthError> {
    match auth {
        Auth::None => Ok(req),
        Auth::Basic { username, password } => Ok(req.basic_auth(username, Some(password))),
        Auth::Bearer { token } => {
            let mut v = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(AuthError::InvalidHeaderValue)?;
            v.set_sensitive(true);
            Ok(req.header(AUTHORIZATION, v))
        }
        Auth::Header { name, value } => {
            let n =
                HeaderName::from_bytes(name.as_bytes()).map_err(AuthError::InvalidHeaderName)?;
            let v = HeaderValue::from_str(value).map_err(AuthError::InvalidHeaderValue)?;
            Ok(req.header(n, v))
        }
        Auth::Query { name, value } => Ok(req.query(&[(name.as_str(), value.as_str())])),
    }
}

/// Checks that `name` can be sent as an HTTP header name.
pub fn validate_header_name(name: &str) -> std::result::Result<(), AuthError> {
    HeaderName::from_bytes(name.as_bytes())
        .map(drop)
        .map_err(AuthError::InvalidHeaderName)
}

/// HTTP client for the llama.cpp `/completions` and `/models` endpoints.
#[derive(Clone)]
pub struct ApiClient {
    client: reqwest::Client,
    base_url: String,
    auth: Auth,
}

#[derive(Deserialize)]
struct CompletionChoice {
    text: Option<String>,
    /// Set in the event that ends the reply.
    finish_reason: Option<IgnoredAny>,
}

#[derive(Default)]
struct CompletionPart {
    text: String,
    finished: bool,
}

#[derive(Deserialize)]
struct CompletionEvent {
    choices: Option<Vec<CompletionChoice>>,
    error: Option<serde_json::Value>,
}

impl CompletionEvent {
    fn parse(data: &[u8]) -> Result<CompletionPart> {
        let event: Self = serde_json::from_slice(data).map_err(|_| ApiError::InvalidCompletion)?;

        if let Some(error) = event.error {
            let message = error
                .get("message")
                .and_then(|value| value.as_str())
                .or_else(|| error.as_str())
                .unwrap_or_default();
            return Err(ApiError::Completion {
                message: truncate_bytes_with_ellipsis(message, MAX_ERROR_BODY_BYTES),
            });
        }
        let choices = event.choices.ok_or(ApiError::MissingField {
            endpoint: "/completions",
            field: "choices",
        })?;
        Ok(choices
            .into_iter()
            .next()
            .map(|choice| CompletionPart {
                text: choice.text.unwrap_or_default(),
                finished: choice.finish_reason.is_some(),
            })
            .unwrap_or_default())
    }
}

#[derive(Clone, Copy)]
enum CompletionMode {
    Stream,
    Complete,
}

enum ErrorBody {
    Excerpt,
    Omit,
}

impl ApiClient {
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        on_error: ErrorBody,
    ) -> Result<reqwest::Response> {
        let response = apply_auth(&self.auth, request)?.send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = match on_error {
            ErrorBody::Excerpt => read_error_body(response).await,
            ErrorBody::Omit => String::new(),
        };
        Err(ApiError::HttpStatus {
            status: status.as_u16(),
            body,
        })
    }

    /// Creates a new client targeting the given base URL (e.g. `http://localhost:5001/v1`).
    ///
    /// When `tls_skip_verify` is true, TLS certificate validation is disabled.
    #[expect(
        clippy::expect_used,
        reason = "reqwest's builder fails only without a TLS backend; install_default_crypto_provider above guarantees one"
    )]
    pub fn new(base_url: &str, tls_skip_verify: bool, auth: Auth) -> Self {
        crate::crypto_provider::install_default_crypto_provider();
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(tls_skip_verify)
            .build()
            .expect("failed to build HTTP client");

        Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            auth,
        }
    }

    /// Queries `GET /models` and returns the first model ID. Fails with
    /// [`ApiError::HttpStatus`] for a non-2xx response, [`ApiError::MissingField`] for a list
    /// without a model, and [`ApiError::Request`] or [`ApiError::Auth`] when the request cannot
    /// be made.
    pub async fn fetch_model_name(&self) -> Result<String> {
        let url = self.models_url();
        let start = Instant::now();
        let name = async {
            let request = self
                .client
                .get(&url)
                .timeout(std::time::Duration::from_secs(5));
            let body: serde_json::Value =
                self.send(request, ErrorBody::Excerpt).await?.json().await?;
            body["data"][0]["id"]
                .as_str()
                .map(String::from)
                .ok_or(ApiError::MissingField {
                    endpoint: "/models",
                    field: "data[0].id",
                })
        }
        .await
        .inspect_err(|error| log_request_failure("client.models", &url, start, error))?;
        tracing::info!(
            phase = "request",
            result = "ok",
            elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
            model_name_bytes = name.len(),
            "client.models"
        );
        Ok(name)
    }

    /// A successful return means the server accepted the prompt. Reading the stream yields
    /// text fragments or a transport, decoding or server error, with [`ApiError::ReplyCutOff`]
    /// for a body that ends before the reply does. Dropping it cancels the read.
    pub async fn stream_completion_tokens(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
    ) -> Result<impl Stream<Item = Result<String>> + use<>> {
        let start = Instant::now();
        let url = self.completions_url();
        let request =
            self.completion_request(prompt, stop_tokens, sampling, CompletionMode::Stream);
        let response = self
            .send(request, ErrorBody::Excerpt)
            .await
            .inspect_err(|err| log_request_failure("client.stream", &url, start, err))?;
        Ok(completion_tokens(response_reader(response), start)
            .inspect_err(move |err| log_request_failure("client.stream", &url, start, err)))
    }

    /// Returns the text of a non-streaming completion or the request, decoding or server error.
    pub async fn complete(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
    ) -> Result<String> {
        let start = Instant::now();
        let request =
            self.completion_request(prompt, stop_tokens, sampling, CompletionMode::Complete);
        let text = async {
            let response = self.send(request, ErrorBody::Excerpt).await?;
            CompletionEvent::parse(&response.bytes().await?)
        }
        .await
        .inspect_err(|err| {
            log_request_failure("client.complete", &self.completions_url(), start, err)
        })?
        .text;
        tracing::info!(
            phase = "done",
            result = "ok",
            elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
            response_bytes = text.len(),
            "client.complete"
        );
        Ok(text)
    }

    /// Fetches `{server}/props` as JSON, logging failures under `log_target`.
    /// Returns `None` on auth, transport, HTTP-status, body-too-large, or body-parse failure.
    async fn fetch_props_json(&self, log_target: &'static str) -> Option<serde_json::Value> {
        let url = format!("{}/props", self.base_url.trim_end_matches("/v1"));
        let start = Instant::now();
        let request = self
            .client
            .get(&url)
            .timeout(std::time::Duration::from_secs(10));
        let result = async {
            let response = self.send(request, ErrorBody::Omit).await?;
            read_props(response_reader(response)).await
        }
        .await;
        result
            .inspect_err(|err| log_request_failure(log_target, &url, start, err))
            .ok()
    }

    /// Queries the llama.cpp server for its context size (`n_ctx`).
    /// Returns `None` if the server doesn't support the endpoint or the field is missing.
    pub async fn fetch_server_context_size(&self) -> Option<usize> {
        let start = Instant::now();
        let json = self.fetch_props_json("client.props").await?;
        let n_ctx = json["default_generation_settings"]["n_ctx"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok());
        tracing::info!(
            phase = "request",
            result = if n_ctx.is_some() { "ok" } else { "missing" },
            elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
            n_ctx,
            "client.props"
        );
        n_ctx
    }

    /// Returns a nonempty chat template, stripping the trailing NULs some servers send.
    pub async fn fetch_server_chat_template(&self) -> Option<String> {
        let start = Instant::now();
        let json = self.fetch_props_json("client.props.chat_template").await?;
        let template = json["chat_template"]
            .as_str()
            .map(|s| s.trim_end_matches('\0'))
            .filter(|s| !s.is_empty());
        tracing::info!(
            phase = "request",
            result = if template.is_some() { "ok" } else { "missing" },
            elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
            template_bytes = template.map(str::len),
            "client.props.chat_template"
        );
        template.map(str::to_owned)
    }

    /// POSTs `body` to `{server}{endpoint}` and extracts a token count from the JSON
    /// response. `extract` returns `None` when the expected value is absent or the
    /// wrong type; `field` is the name recorded in `ApiError::MissingField`.
    async fn tokenize_request(
        &self,
        endpoint: &'static str,
        body: serde_json::Value,
        log_target: &'static str,
        field: &'static str,
        extract: fn(&serde_json::Value) -> Option<usize>,
    ) -> Result<usize> {
        let url = format!("{}{}", self.base_url.trim_end_matches("/v1"), endpoint);
        let start = Instant::now();
        let request = self.client.post(&url).json(&body);
        let count = async {
            let response = self.send(request, ErrorBody::Omit).await?;
            let json = response.json().await?;
            extract(&json).ok_or(ApiError::MissingField { endpoint, field })
        }
        .await
        .inspect_err(|err| log_request_failure(log_target, &url, start, err))?;

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::debug!(
            phase = "request",
            result = "ok",
            elapsed_ms = elapsed_ms,
            count = count,
            "{}",
            log_target
        );
        Ok(count)
    }

    /// Calls `POST {server}/tokenize` with the given text and returns the token count.
    /// When `add_special` is true, BOS/EOS tokens are included in the count.
    pub async fn tokenize(&self, text: &str, add_special: bool) -> Result<usize> {
        let body = serde_json::json!({ "content": text, "add_special": add_special });
        self.tokenize_request("/tokenize", body, "client.tokenize", "tokens", |json| {
            json["tokens"].as_array().map(|a| a.len())
        })
        .await
    }

    /// Calls `POST {server}/api/extra/tokencount` (KoboldCPP) with the given text and returns the token count.
    /// KoboldCPP does not expose an `add_special` toggle; it always counts as the configured model does.
    pub async fn tokenize_kobold(&self, text: &str) -> Result<usize> {
        let body = serde_json::json!({ "prompt": text });
        self.tokenize_request(
            "/api/extra/tokencount",
            body,
            "client.tokenize_kobold",
            "value",
            |json| json["value"].as_u64().map(|v| v as usize),
        )
        .await
    }

    /// A client sending to `base_url` with this one's authentication and TLS settings.
    pub fn at_base_url(&self, base_url: &str) -> Self {
        Self {
            client: self.client.clone(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            auth: self.auth.clone(),
        }
    }

    fn models_url(&self) -> String {
        format!("{}/models", self.base_url)
    }

    fn completions_url(&self) -> String {
        format!("{}/completions", self.base_url)
    }

    /// The URL of the model list as [`shown_url`] renders it.
    pub fn shown_models_url(&self) -> String {
        shown_url(&self.models_url())
    }

    /// The URL of completion requests as [`shown_url`] renders it.
    pub fn shown_completions_url(&self) -> String {
        shown_url(&self.completions_url())
    }

    fn completion_request(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
        mode: CompletionMode,
    ) -> reqwest::RequestBuilder {
        let operation = match mode {
            CompletionMode::Stream => "client.stream",
            CompletionMode::Complete => "client.complete",
        };
        let body = json!({
            "prompt": prompt,
            "stream": matches!(mode, CompletionMode::Stream),
            "temperature": sampling.temperature,
            "max_tokens": sampling.max_tokens,
            "top_k": sampling.top_k,
            "top_p": sampling.top_p,
            "min_p": sampling.min_p,
            "repeat_last_n": sampling.repeat_last_n,
            "repeat_penalty": sampling.repeat_penalty,
            "stop": stop_tokens,
            "samplers": ["top_k", "top_p", "min_p", "temperature"],
        });
        tracing::info!(
            operation,
            phase = "start",
            prompt_bytes = prompt.len(),
            stop_token_count = stop_tokens.len(),
            max_tokens = sampling.max_tokens,
            temperature = sampling.temperature,
            "completion request"
        );
        self.client.post(self.completions_url()).json(&body)
    }
}

fn log_request_failure(operation: &str, url: &str, start: Instant, error: &ApiError) {
    tracing::error!(
        operation,
        url = shown_url(url),
        phase = "request",
        result = "error",
        elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
        error = %error_chain(error),
        "request failed"
    );
}

fn response_reader(response: reqwest::Response) -> impl AsyncBufRead + Unpin {
    response
        .bytes_stream()
        .map_err(|error| io::Error::other(ApiError::from(error)))
        .into_async_read()
}

async fn read_props(reader: impl AsyncRead + Unpin) -> Result<serde_json::Value> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_PROPS_BODY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > MAX_PROPS_BODY_BYTES {
        return Err(ApiError::PropsTooLarge {
            limit: MAX_PROPS_BODY_BYTES,
        });
    }
    serde_json::from_slice(&bytes).map_err(ApiError::InvalidProps)
}

/// The first [`MAX_ERROR_BODY_BYTES`] of a non-2xx response body as text, reading no further. A
/// bracketed note ends it when the body was longer, or when reading it failed part-way.
async fn read_error_body(mut response: reqwest::Response) -> String {
    let mut excerpt = Vec::new();
    let note = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let room = MAX_ERROR_BODY_BYTES - excerpt.len();
                excerpt.extend_from_slice(&chunk[..chunk.len().min(room)]);
                if chunk.len() > room {
                    break Some(format!("[body cut after {MAX_ERROR_BODY_BYTES} bytes]"));
                }
            }
            Ok(None) => break None,
            Err(error) => {
                break Some(format!(
                    "[reading the body failed: {}]",
                    error_chain(&ApiError::from(error))
                ));
            }
        }
    };
    let Some(note) = note else {
        return String::from_utf8_lossy(&excerpt).into_owned();
    };
    // An excerpt that stops inside a character drops the part of it that was read.
    if let Err(error) = std::str::from_utf8(&excerpt)
        && error.error_len().is_none()
    {
        excerpt.truncate(error.valid_up_to());
    }
    format!("{} {note}", String::from_utf8_lossy(&excerpt))
}

/// The most telling thing a completion body has held so far, the least telling first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Seen {
    Nothing,
    /// A line that no event stream has, such as one of a web page.
    OtherText,
    Event,
    Finish,
}

/// Whether `line` is a comment or a field of an event stream that carries no data.
fn is_stream_control(line: &[u8]) -> bool {
    [":", "event:", "id:", "retry:"]
        .iter()
        .any(|start| line.starts_with(start.as_bytes()))
}

const DATA_FIELD: &[u8] = b"data:";

// llama.cpp sends one JSON value per data line. Reading whole lines reassembles UTF-8 across
// HTTP chunks. A server using multi-line SSE data would need event framing here.
// `[DONE]` or a finish reason ends the reply: without either, the end of the body is a lost
// connection, because HTTP/1.0 responses end by closing it, unless the body was never a stream.
// A last line with no line break may be the beginning of an event, which is then left out.
fn completion_tokens(
    reader: impl AsyncBufRead + Unpin,
    start: Instant,
) -> impl Stream<Item = Result<String>> {
    stream::try_unfold(
        (reader, Seen::Nothing, 0usize, 0usize),
        move |(mut reader, mut seen, response_bytes, token_chunks)| async move {
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) if seen == Seen::Finish => break,
                    Ok(0) if seen == Seen::OtherText => return Err(ApiError::InvalidCompletion),
                    Ok(0) => return Err(ApiError::ReplyCutOff),
                    Ok(_) => {}
                    Err(error) => return Err(error.into()),
                }
                let whole = line.ends_with(b"\n");
                let line = line.trim_ascii();
                let data = match line.strip_prefix(DATA_FIELD) {
                    Some(data) => data.trim_ascii(),
                    None if line.starts_with(b"{") => line,
                    None => {
                        let cut_field = !whole && DATA_FIELD.starts_with(line);
                        if !line.is_empty() && !cut_field && !is_stream_control(line) {
                            seen = seen.max(Seen::OtherText);
                        }
                        continue;
                    }
                };
                if data == b"[DONE]" {
                    break;
                }
                let part = match CompletionEvent::parse(data) {
                    Err(ApiError::InvalidCompletion) if !whole => continue,
                    part => part?,
                };
                seen = seen.max(if part.finished {
                    Seen::Finish
                } else {
                    Seen::Event
                });
                if !part.text.is_empty() {
                    let next = (
                        reader,
                        seen,
                        response_bytes + part.text.len(),
                        token_chunks + 1,
                    );
                    return Ok(Some((part.text, next)));
                }
            }
            tracing::info!(
                phase = "done",
                result = "ok",
                elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
                response_bytes,
                token_chunks,
                "client.stream"
            );
            Ok(None)
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing::field::{Field, Visit};
    use tracing::{Event, Subscriber};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
    use tracing_subscriber::registry;

    use super::*;
    use crate::error::user_text;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn a_split_inside_a_record_or_character_never_changes_the_reply() {
        let wire = concat!(
            ": ping\n\n",
            "data: {\"choices\":[{\"text\":\"café\"}]}\r\n\r\n",
            "data:{\"choices\":[{\"text\":\"終\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{}}\n\n",
            "data: [DONE]\n\ndata: garbage\n\n",
        )
        .as_bytes();
        for split in 0..=wire.len() {
            let chunks = stream::iter([Ok(&wire[..split]), Ok(&wire[split..])]);
            let tokens: Vec<_> = completion_tokens(chunks.into_async_read(), Instant::now())
                .try_collect()
                .await
                .unwrap();
            assert_eq!(tokens, ["café", "終"], "split at {split}");
        }
    }

    #[tokio::test]
    async fn a_broken_event_fails_the_stream_without_logging_its_contents() {
        for line in [
            "data: {\"error\":{\"message\":\"private\"}}\n\n",
            "data: {\"private\":true}\n\n",
            "data: {private\n\n",
        ] {
            let error = completion_tokens(line.as_bytes(), Instant::now())
                .try_collect::<Vec<_>>()
                .await
                .unwrap_err();
            assert!(!error_chain(&error).contains("private"));
        }
    }

    #[tokio::test]
    async fn only_a_finish_reason_or_done_ends_a_reply() {
        const TEXT: &str = "data: {\"choices\":[{\"text\":\"Hi\",\"finish_reason\":null}]}\n\n";
        const FINISH: &str = "data: {\"choices\":[{\"text\":\"\",\"finish_reason\":\"stop\"}]}\n\n";
        const DONE: &str = "data: [DONE]\n\n";
        let reset = || Err(io::Error::from(io::ErrorKind::ConnectionReset));
        for (wire, complete) in [
            (vec![Ok(TEXT), Ok(DONE)], true),
            (vec![Ok(TEXT), Ok(FINISH)], true),
            (vec![Ok(TEXT), Ok(FINISH), reset()], true),
            (vec![Ok(TEXT)], false),
            (vec![Ok(TEXT), reset()], false),
            (vec![Ok(TEXT), Ok(TEXT.trim_end())], false),
            (vec![Ok(TEXT), Ok(FINISH.trim_end())], true),
            (vec![Ok(TEXT), Ok(FINISH), Ok("data: [DO")], true),
            (vec![], false),
        ] {
            let case = format!("{wire:?}");
            let reader = stream::iter(wire).into_async_read();

            let read = completion_tokens(reader, Instant::now())
                .try_collect::<String>()
                .await;

            assert_eq!(read.is_ok(), complete, "{case}: {read:?}");
        }
    }

    #[tokio::test]
    async fn a_stream_that_closes_anywhere_inside_an_event_is_cut_off() {
        let event = "data: {\"choices\":[{\"text\":\"café\"}]}".as_bytes();
        for end in 0..event.len() {
            let wire = [event, b"\n\n", &event[..end]].concat();

            let error = completion_tokens(&*wire, Instant::now())
                .try_collect::<String>()
                .await
                .unwrap_err();

            assert!(
                matches!(error, ApiError::ReplyCutOff),
                "cut at {end}: {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_body_without_events_is_cut_off_unless_it_holds_something_else() {
        for (body, cut_off) in [
            ("", true),
            (": ping\n\nevent: open\nid: 1\nretry: 10\n\n", true),
            ("dat", true),
            ("data: {\"choi", true),
            ("data: {\"choi\n", false),
            ("<html>\n<body>Sign in</body>\n</html>", false),
            (": ping\n\nnot found", false),
        ] {
            let error = completion_tokens(body.as_bytes(), Instant::now())
                .try_collect::<String>()
                .await
                .unwrap_err();

            assert_eq!(matches!(error, ApiError::ReplyCutOff), cut_off, "{body}");
            assert_eq!(
                matches!(error, ApiError::InvalidCompletion),
                !cut_off,
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn tokenize_returns_token_count() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tokens": [1, 2, 3, 4, 5]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let count = client.tokenize("hello world", true).await.unwrap();
        assert_eq!(count, 5);
    }

    #[tokio::test]
    async fn tokenize_returns_error_on_server_failure() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.tokenize("hello", true).await.is_err());
    }

    #[tokio::test]
    async fn tokenize_kobold_returns_value_count() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": 5,
                "ids": [1, 22177, 1044, 4304, 1033]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let count = client.tokenize_kobold("Hello, world!").await.unwrap();
        assert_eq!(count, 5);
    }

    #[tokio::test]
    async fn tokenize_kobold_returns_error_on_server_failure() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.tokenize_kobold("hello").await.is_err());
    }

    #[tokio::test]
    async fn tokenize_kobold_errors_when_value_missing() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ids": [1, 2, 3]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.tokenize_kobold("hello").await.is_err());
    }

    #[tokio::test]
    async fn fetch_server_chat_template_returns_template_field() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "chat_template": "{% for m in messages %}{{ m.role }}{% endfor %}",
                "default_generation_settings": { "n_ctx": 8192 }
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let template = client.fetch_server_chat_template().await;
        assert!(template.is_some());
        assert!(template.unwrap().contains("messages"));
    }

    #[tokio::test]
    async fn fetch_server_chat_template_returns_none_when_missing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "default_generation_settings": { "n_ctx": 8192 }
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.fetch_server_chat_template().await.is_none());
    }

    #[tokio::test]
    async fn fetch_server_chat_template_strips_trailing_nul() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "chat_template": "hello\u{0000}\u{0000}"
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert_eq!(
            client.fetch_server_chat_template().await.as_deref(),
            Some("hello")
        );
    }

    #[tokio::test]
    async fn props_reads_at_most_one_byte_past_the_limit() {
        let mut bytes = b"{}".to_vec();
        bytes.resize(MAX_PROPS_BODY_BYTES, b' ');
        assert_eq!(read_props(&bytes[..]).await.unwrap(), json!({}));

        bytes.extend_from_slice(b"  more body data");
        let mut reader = &bytes[..];
        assert!(matches!(
            read_props(&mut reader).await,
            Err(ApiError::PropsTooLarge { .. })
        ));
        assert_eq!(reader, b" more body data");
    }

    #[tokio::test]
    async fn fetch_props_rejects_body_over_max_bytes() {
        let server = MockServer::start().await;
        // Oversized body: padded JSON object larger than MAX_PROPS_BODY_BYTES.
        let padding = "x".repeat(MAX_PROPS_BODY_BYTES);
        let body = format!(r#"{{"chat_template":"{padding}"}}"#);
        assert!(body.len() > MAX_PROPS_BODY_BYTES);
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.fetch_server_chat_template().await.is_none());
        assert!(client.fetch_server_context_size().await.is_none());
    }

    /// The whole reply to `prompt`, read as a stream.
    async fn streamed(client: &ApiClient, prompt: &str) -> Result<String> {
        client
            .stream_completion_tokens(prompt, &[], &SamplingParams::default())
            .await?
            .try_collect()
            .await
    }

    /// The body of the error each request that reads one returns when the server answers 500
    /// with `body`.
    async fn error_bodies(body: &str) -> [String; 2] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string(body))
            .mount(&server)
            .await;
        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, Auth::None);
        let sampling = SamplingParams::default();

        let complete = client.complete("hi", &[], &sampling).await;
        let stream = streamed(&client, "hi").await;

        [complete, stream].map(|result| match result {
            Err(ApiError::HttpStatus { status: 500, body }) => body,
            other => panic!("expected the HTTP status error, got {other:?}"),
        })
    }

    #[tokio::test]
    async fn an_error_body_up_to_the_limit_is_kept_whole() {
        let body = "a".repeat(MAX_ERROR_BODY_BYTES);

        for read in error_bodies(&body).await {
            assert_eq!(read, body);
        }
    }

    #[tokio::test]
    async fn a_longer_error_body_is_cut_at_the_limit_and_says_so() {
        let body = "a".repeat(MAX_ERROR_BODY_BYTES * 64);

        for read in error_bodies(&body).await {
            assert_eq!(
                read,
                format!(
                    "{} [body cut after 4096 bytes]",
                    "a".repeat(MAX_ERROR_BODY_BYTES)
                )
            );
        }
    }

    #[tokio::test]
    async fn a_cut_inside_a_character_drops_that_character() {
        let kept = "a".repeat(MAX_ERROR_BODY_BYTES - 1);
        let body = format!("{kept}\u{e9} and more");

        for read in error_bodies(&body).await {
            assert_eq!(read, format!("{kept} [body cut after 4096 bytes]"));
        }
    }

    #[tokio::test]
    async fn a_model_lookup_error_carries_only_the_excerpt() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(503).set_body_string("m".repeat(MAX_ERROR_BODY_BYTES * 2)),
            )
            .mount(&server)
            .await;
        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, Auth::None);

        let error = user_text(&client.fetch_model_name().await.unwrap_err());

        assert!(error.ends_with("[body cut after 4096 bytes]"), "{error}");
        assert_eq!(error.matches('m').count(), MAX_ERROR_BODY_BYTES);
    }

    /// Every event's fields, as they would be written to a log.
    #[derive(Clone, Default)]
    struct CapturedLog(Arc<Mutex<String>>);

    impl CapturedLog {
        fn text(&self) -> String {
            self.0.lock().unwrap().clone()
        }
    }

    impl<S: Subscriber> Layer<S> for CapturedLog {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            let mut text = self.0.lock().unwrap();
            event.record(&mut FieldText(&mut text));
            text.push('\n');
        }
    }

    struct FieldText<'a>(&'a mut String);

    impl Visit for FieldText<'_> {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!("{}={value:?} ", field.name()));
        }
    }

    #[tokio::test]
    async fn a_failed_request_logs_its_status_but_not_a_body_echoing_the_prompt() {
        const PROMPT: &str = "the user's private chat text";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(500).set_body_string(format!("cannot answer: {PROMPT}")),
            )
            .mount(&server)
            .await;
        let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
        let sampling = SamplingParams::default();
        let log = CapturedLog::default();
        let _guard = tracing::subscriber::set_default(registry().with(log.clone()));

        let streamed = streamed(&client, PROMPT).await.unwrap_err();
        client.complete(PROMPT, &[], &sampling).await.unwrap_err();
        crate::summarize::Summarizer::new(client, PROMPT.to_owned())
            .summarize(
                None,
                &[],
                4096,
                &crate::tokenizer::TokenCounter::new_with_backend(
                    crate::tokenizer::TokenizerBackend::Heuristic(
                        crate::tokenizer::HeuristicTokenizer::standard(),
                    ),
                ),
                &adamantine_core::files::NullFileSummaryLookup,
            )
            .await
            .unwrap_err();

        let logged = log.text();
        assert!(logged.contains("client.stream"), "{logged}");
        assert!(logged.contains("summarize.run"), "{logged}");
        assert!(logged.contains("API returned 500"), "{logged}");
        assert!(!logged.contains(PROMPT), "{logged}");
        assert!(user_text(&streamed).ends_with(&format!("cannot answer: {PROMPT}")));
    }

    fn test_client() -> reqwest::Client {
        crate::crypto_provider::install_default_crypto_provider();
        reqwest::Client::new()
    }

    #[test]
    fn auth_error_reports_no_source() {
        let inner = HeaderName::from_bytes(b"bad header").expect_err("space is invalid");
        let err = AuthError::InvalidHeaderName(inner);
        assert!(std::error::Error::source(&err).is_none());
    }

    #[test]
    fn invalid_header_name_display_wraps_source_message() {
        let inner = HeaderName::from_bytes(b"bad header").expect_err("space is invalid");
        let expected = format!("invalid header name: {inner}");
        let err = AuthError::InvalidHeaderName(inner);
        assert_eq!(err.to_string(), expected);
    }

    #[test]
    fn invalid_header_value_display_wraps_source_message() {
        let inner = HeaderValue::from_str("bad\nvalue").expect_err("newline is invalid");
        let expected = format!("invalid header value: {inner}");
        let err = AuthError::InvalidHeaderValue(inner);
        assert_eq!(err.to_string(), expected);
    }

    #[test]
    fn apply_none_adds_no_headers() {
        let client = test_client();
        let req = apply_auth(&Auth::None, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        assert!(req.headers().get(reqwest::header::AUTHORIZATION).is_none());
        assert_eq!(req.url().query(), None);
    }

    #[test]
    fn apply_basic_sets_authorization_basic() {
        let client = test_client();
        let auth = Auth::Basic {
            username: "user".into(),
            password: "pass".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        let header = req.headers().get(reqwest::header::AUTHORIZATION).unwrap();
        assert_eq!(header.to_str().unwrap(), "Basic dXNlcjpwYXNz");
    }

    #[test]
    fn apply_bearer_sets_authorization_bearer() {
        let client = test_client();
        let auth = Auth::Bearer {
            token: "sk-abc".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        let header = req.headers().get(reqwest::header::AUTHORIZATION).unwrap();
        assert_eq!(header.to_str().unwrap(), "Bearer sk-abc");
    }

    #[test]
    fn a_bearer_token_http_does_not_allow_is_refused_as_a_login_and_not_shown_in_debug() {
        let client = test_client();
        let apply = |token: &str| {
            let auth = Auth::Bearer {
                token: token.into(),
            };
            apply_auth(&auth, client.post("http://example.com/"))
        };

        assert!(matches!(
            apply("hunter2\n"),
            Err(AuthError::InvalidHeaderValue(_))
        ));
        let sent = apply("hunter2").unwrap().build().unwrap();
        assert!(!format!("{:?}", sent.headers()).contains("hunter2"));
    }

    #[test]
    fn apply_header_sets_custom_header() {
        let client = test_client();
        let auth = Auth::Header {
            name: "X-Api-Key".into(),
            value: "abc".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            req.headers().get("x-api-key").unwrap().to_str().unwrap(),
            "abc"
        );
    }

    #[test]
    fn apply_header_invalid_name_returns_error() {
        let client = test_client();
        let auth = Auth::Header {
            name: "bad name".into(),
            value: "v".into(),
        };
        assert!(apply_auth(&auth, client.post("http://example.com/")).is_err());
    }

    #[test]
    fn apply_query_appends_url_encoded_pair() {
        let client = test_client();
        let auth = Auth::Query {
            name: "api key".into(),
            value: "a/b c".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/foo"))
            .unwrap()
            .build()
            .unwrap();
        let query = req.url().query().unwrap();
        assert!(
            query.contains("api+key=a%2Fb+c") || query.contains("api%20key=a%2Fb%20c"),
            "unexpected query encoding: {query}"
        );
    }

    #[test]
    fn apply_query_preserves_existing_query_params() {
        let client = test_client();
        let auth = Auth::Query {
            name: "k".into(),
            value: "v".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/?existing=1"))
            .unwrap()
            .build()
            .unwrap();
        let query = req.url().query().unwrap();
        assert!(query.contains("existing=1"));
        assert!(query.contains("k=v"));
    }

    #[tokio::test]
    async fn an_invalid_header_name_fails_the_request_before_it_is_sent() {
        let server = MockServer::start().await;
        let client = ApiClient::new(
            &format!("{}/v1", server.uri()),
            false,
            Auth::Header {
                name: "X Key".into(),
                value: "v".into(),
            },
        );

        let error = client.fetch_model_name().await.unwrap_err();

        assert!(
            matches!(error, ApiError::Auth(AuthError::InvalidHeaderName(_))),
            "{error:?}"
        );
        assert!(user_text(&error).contains("invalid header name"));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_empty_bearer_token_is_sent_and_the_servers_refusal_is_the_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let client = ApiClient::new(
            &format!("{}/v1", server.uri()),
            false,
            Auth::Bearer {
                token: String::new(),
            },
        );

        let error = client.fetch_model_name().await.unwrap_err();

        assert!(
            matches!(error, ApiError::HttpStatus { status: 401, .. }),
            "{error:?}"
        );
        assert_eq!(user_text(&error), "API returned 401");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].headers["authorization"], "Bearer");
    }

    /// Closed port + Auth::Query must never leak the secret via error Display or Debug.
    #[tokio::test]
    async fn query_auth_secret_absent_from_connection_errors() {
        const SECRET: &str = "ADAMANTINE_SECRET_TOKEN_123";
        let auth = Auth::Query {
            name: "api_key".into(),
            value: SECRET.into(),
        };
        // Port 9 is conventionally closed / discard; connection fails quickly.
        let client = ApiClient::new("http://127.0.0.1:9/v1", false, auth);
        let sampling = SamplingParams::default();
        let shown = |error: &ApiError| format!("{}\n{error:?}", error_chain(error));

        let fetch_err = shown(&client.fetch_model_name().await.unwrap_err());
        assert!(
            !fetch_err.contains(SECRET),
            "fetch_model_name leaked secret: {fetch_err}"
        );

        let complete_err = shown(&client.complete("hi", &[], &sampling).await.unwrap_err());
        assert!(
            !complete_err.contains(SECRET),
            "complete leaked secret: {complete_err}"
        );

        let stream_err = shown(&streamed(&client, "hi").await.unwrap_err());
        assert!(
            !stream_err.contains(SECRET),
            "stream_completion_tokens leaked secret: {stream_err}"
        );
    }

    #[tokio::test]
    async fn a_url_no_request_can_be_made_to_is_left_out_of_the_error() {
        for url in [
            "ann:hunter2@127.0.0.1:1/v1",
            "ftp://ann:hunter2@127.0.0.1:1/v1",
            "http://ann:hunter2@:1/v1",
        ] {
            let client = ApiClient::new(url, false, Auth::None);

            let error = client.fetch_model_name().await.unwrap_err();

            let shown = format!("{} {error:?}", error_chain(&error));
            assert!(!shown.contains("hunter2"), "{shown}");
        }
    }

    #[tokio::test]
    async fn a_refused_connection_says_why_and_hides_the_urls_secrets() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = ApiClient::new(
            &format!("http://someone:pass)word@{address}/v1"),
            false,
            Auth::Query {
                name: "api_key".into(),
                value: "query)secret".into(),
            },
        );

        let error = client
            .complete("hi", &[], &SamplingParams::default())
            .await
            .unwrap_err();

        let chain = error_chain(&error);
        assert_eq!(error.to_string(), "HTTP request failed");
        assert!(chain.to_lowercase().contains("refused"), "{chain}");
        for secret in ["pass)word", "pass%29word", "query)secret", "query%29secret"] {
            assert!(!chain.contains(secret), "{chain}");
            assert!(!format!("{error:?}").contains(secret), "{error:?}");
        }
    }
}
