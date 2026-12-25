//! Why a reply's request did not complete, in the words the desktop app and `admc` show.

use std::error::Error;
use std::fmt;
use std::io;

use adamantine_core::text::truncate_bytes_with_ellipsis;
use adamantine_protocol::ApiError;
use adamantine_protocol::client::{ApiClient, AuthError};
use adamantine_protocol::error::user_text;

/// How much of what the server said about its failure the words quote.
const MAX_QUOTED_BYTES: usize = 500;

/// A request that did not complete. `Display` says what happened and then what to do about it,
/// with the meaning ahead of the address, because the desktop app cuts the words to two lines. It
/// names the server at most once and never a login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyFailure {
    pub kind: FailureKind,
    /// Where the request went, as [`ApiClient::shown_completions_url`] renders it.
    pub url: String,
    /// The error with its causes and the server's answer as they came, for who wants to look
    /// further than the words. It can quote the chat, so it is never logged.
    pub details: String,
}

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureKind {
    /// The login cannot be sent for its header name, so nothing was.
    LoginHeaderName,
    /// The login cannot be sent for its header value or bearer token, so nothing was.
    LoginValue,
    /// The server's URL is not one a request can go to.
    NotAnAddress,
    NothingListening,
    /// The server was reached and no TLS session came about.
    NotSecure,
    NoAnswer,
    /// The server answered, with a status that refuses the request. `said` is empty when it gave
    /// no reason that reads as a sentence.
    Refused {
        status: u16,
        said: String,
    },
    /// The server accepted the request and reported an error in place of the rest of the reply.
    ServerError {
        said: String,
    },
    /// The connection ended before the reply did.
    ConnectionLost,
    /// What the server sent is not a reply.
    Unreadable,
}

impl ReplyFailure {
    /// The failure of a completion request of `client` that ended in `error`.
    pub(crate) fn new(client: &ApiClient, error: &ApiError) -> Self {
        Self {
            kind: kind(error),
            url: client.shown_completions_url(),
            details: user_text(error),
        }
    }
}

fn kind(error: &ApiError) -> FailureKind {
    match error {
        ApiError::Auth(AuthError::InvalidHeaderName(_)) => FailureKind::LoginHeaderName,
        ApiError::Auth(AuthError::InvalidHeaderValue(_)) => FailureKind::LoginValue,
        ApiError::Request(error) if error.is_builder() => FailureKind::NotAnAddress,
        ApiError::Request(error) if error.is_connect() => connect_cause(error),
        ApiError::Request(error) if error.is_redirect() => FailureKind::Unreadable,
        ApiError::Request(_) | ApiError::Io(_) | ApiError::ReplyCutOff => {
            FailureKind::ConnectionLost
        }
        ApiError::HttpStatus { status, body } => FailureKind::Refused {
            status: *status,
            said: refusal_words(body),
        },
        ApiError::Completion { message } => FailureKind::ServerError {
            said: quoted(message),
        },
        // The last four come only from other requests.
        ApiError::InvalidCompletion
        | ApiError::MissingField { .. }
        | ApiError::PropsTooLarge { .. }
        | ApiError::InvalidProps(_)
        | ApiError::Timeout(_)
        | ApiError::TokenizerUnavailable => FailureKind::Unreadable,
    }
}

/// Why no connection was made. The operating system and the TLS library report theirs as
/// [`io::Error`]s somewhere below `error`.
fn connect_cause(error: &(dyn Error + 'static)) -> FailureKind {
    std::iter::successors(Some(error), |&cause| next_cause(cause))
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .find_map(|cause| match cause.kind() {
            io::ErrorKind::ConnectionRefused => Some(FailureKind::NothingListening),
            io::ErrorKind::InvalidData => Some(FailureKind::NotSecure),
            _ => None,
        })
        .unwrap_or(FailureKind::NoAnswer)
}

/// The error right below `error`. The `source` of an [`io::Error`] skips the error it wraps and
/// gives that one's cause.
fn next_cause<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a (dyn Error + 'static)> {
    match error
        .downcast_ref::<io::Error>()
        .and_then(io::Error::get_ref)
    {
        Some(wrapped) => Some(wrapped),
        None => error.source(),
    }
}

/// The reason a server gave in the `body` of a refusal, on one line and cut when long, or empty
/// when it gave none.
pub(crate) fn refusal_words(body: &str) -> String {
    quoted(&refusal_reason(body))
}

/// The reason in the body of a refusal: in JSON, the first string among `error.message`, `error`,
/// `message` and `detail`, else each `msg` of a `detail` list, and empty for any other JSON. A body
/// that is not JSON is the reason itself, unless it is a web page.
fn refusal_reason(body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(json) => [
            &json["error"]["message"],
            &json["error"],
            &json["message"],
            &json["detail"],
        ]
        .into_iter()
        .find_map(serde_json::Value::as_str)
        .map_or_else(|| validation_messages(&json["detail"]), str::to_owned),
        Err(_) if body.trim_start().starts_with('<') => String::new(),
        Err(_) => body.to_owned(),
    }
}

/// The messages of a `detail` that lists what is wrong with each field of a request, as FastAPI
/// sends it with status 422. Empty for any other `detail`.
fn validation_messages(detail: &serde_json::Value) -> String {
    let messages: Vec<&str> = detail
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|problem| problem["msg"].as_str())
        .collect();
    messages.join("; ")
}

/// `text` on one line, cut to [`MAX_QUOTED_BYTES`].
fn quoted(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_bytes_with_ellipsis(&line, MAX_QUOTED_BYTES)
}

/// What the server `said` as the reason that follows a statement, without its full stop.
fn because(said: &str) -> String {
    match said.trim_end_matches('.') {
        "" => String::new(),
        said => format!(": {said}"),
    }
}

impl fmt::Display for ReplyFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url = &self.url;
        match &self.kind {
            FailureKind::LoginHeaderName => f.write_str(
                "The login could not be sent: its header name is empty or has a character that \
                 header names cannot have. Correct it in the connection settings.",
            ),
            FailureKind::LoginValue => f.write_str(
                "The login could not be sent: its value or token has a character, such as a line \
                 break, that cannot be sent. Correct it in the connection settings.",
            ),
            FailureKind::NotAnAddress => write!(
                f,
                "The server's address is not valid: {url} is not a whole http or https address. \
                 Correct it in the connection settings."
            ),
            FailureKind::NothingListening => write!(
                f,
                "Could not reach the server: nothing is running at {url}. Start the server, or \
                 correct the address in the connection settings."
            ),
            FailureKind::NotSecure => write!(
                f,
                "Could not make a secure connection to {url}. Check that the server uses \
                 https and that its certificate is valid."
            ),
            FailureKind::NoAnswer => write!(
                f,
                "Could not reach the server: no answer from {url}. Check the address and your \
                 network connection."
            ),
            FailureKind::Refused { status, said } => write!(
                f,
                "The server answered with HTTP status {status}{} ({url}). {}",
                because(said),
                refusal_advice(*status)
            ),
            FailureKind::ServerError { said } => write!(
                f,
                "The server stopped with an error{}. Try again, or look in the server's log.",
                because(said)
            ),
            FailureKind::ConnectionLost => write!(
                f,
                "The connection was lost before the reply ended. Check that the server at {url} \
                 is still running, then try again."
            ),
            FailureKind::Unreadable => write!(
                f,
                "The server's answer could not be read. Check the address in the connection \
                 settings: {url} must be that of a completions API."
            ),
        }
    }
}

fn refusal_advice(status: u16) -> &'static str {
    match status {
        401 | 403 => "Check the login in the connection settings.",
        404 | 405 => "Check the address in the connection settings.",
        429 | 503 => "Wait a moment, then try again.",
        _ => "Try again, or look in the server's log.",
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::Auth;
    use adamantine_core::sampling::SamplingParams;
    use futures_util::TryStreamExt as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    const OK: &str = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n";
    const TEXT: &str = "data: {\"choices\":[{\"text\":\"Half\"}]}\n\n";

    /// The address of a server that answers one request with `answer` and closes the connection.
    async fn answering(answer: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await.unwrap();
            socket.write_all(answer.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        });
        address
    }

    fn refusal(status: u16, body: &str) -> String {
        format!(
            "HTTP/1.1 {status} Refused\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// Asserts that the failure of a request to `base_url` with `login` says `words`, in which
    /// `ADDRESS` stands for `address`.
    async fn assert_words(base_url: &str, login: Auth, address: &str, words: &str) {
        let client = ApiClient::new(base_url, false, login);
        let read = async {
            client
                .stream_completion_tokens("Hi", &[], &SamplingParams::default())
                .await?
                .try_collect::<String>()
                .await
        };
        let failure = ReplyFailure::new(&client, &read.await.unwrap_err());
        assert_eq!(
            failure.to_string().replace(address, "ADDRESS"),
            words,
            "{failure:?}"
        );
        assert!(!format!("{failure:?}").contains("hunter2"), "{failure:?}");
    }

    #[tokio::test]
    async fn a_server_that_answered_is_never_called_unreachable() {
        for (answer, words) in [
            (
                refusal(
                    500,
                    "{\"error\":{\"code\":500,\"message\":\"Out of\\nmemory.\"}}",
                ),
                "The server answered with HTTP status 500: Out of memory \
                 (http://ADDRESS/v1/completions). Try again, or look in the server's log.",
            ),
            (
                refusal(401, "no key"),
                "The server answered with HTTP status 401: no key (http://ADDRESS/v1/completions). \
                 Check the login in the connection settings.",
            ),
            (
                refusal(404, "<html><body>Not here</body></html>"),
                "The server answered with HTTP status 404 (http://ADDRESS/v1/completions). Check \
                 the address in the connection settings.",
            ),
            (
                refusal(503, ""),
                "The server answered with HTTP status 503 (http://ADDRESS/v1/completions). Wait a \
                 moment, then try again.",
            ),
            (
                format!("{OK}{TEXT}data: {{\"error\":{{\"message\":\"Model disconnected\"}}}}\n\n"),
                "The server stopped with an error: Model disconnected. Try again, or look in the \
                 server's log.",
            ),
            (
                format!("{OK}{TEXT}"),
                "The connection was lost before the reply ended. Check that the server at \
                 http://ADDRESS/v1/completions is still running, then try again.",
            ),
            (
                format!(
                    "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{TEXT}\r\n",
                    TEXT.len()
                ),
                "The connection was lost before the reply ended. Check that the server at \
                 http://ADDRESS/v1/completions is still running, then try again.",
            ),
            (
                format!("{OK}<html>\n<body>Sign in</body>\n</html>"),
                "The server's answer could not be read. Check the address in the connection \
                 settings: http://ADDRESS/v1/completions must be that of a completions API.",
            ),
            (
                format!("{OK}data: not json\n\n"),
                "The server's answer could not be read. Check the address in the connection \
                 settings: http://ADDRESS/v1/completions must be that of a completions API.",
            ),
        ] {
            let address = answering(answer).await;
            assert_words(
                &format!("http://ann:hunter2@{address}/v1"),
                Auth::None,
                &address,
                words,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn a_request_that_reached_no_server_says_why_without_the_login() {
        let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed = unused.local_addr().unwrap().to_string();
        drop(unused);
        assert_words(
            &format!("http://ann:hunter2@{closed}/v1"),
            Auth::None,
            &closed,
            "Could not reach the server: nothing is running at http://ADDRESS/v1/completions. \
             Start the server, or correct the address in the connection settings.",
        )
        .await;
        let plain = answering(refusal(400, "")).await;
        assert_words(
            &format!("https://ann:hunter2@{plain}/v1"),
            Auth::None,
            &plain,
            "Could not make a secure connection to https://ADDRESS/v1/completions. Check that the \
             server uses https and that its certificate is valid.",
        )
        .await;
        assert_words(
            "ann:hunter2@h:1/v1",
            Auth::None,
            "h:1",
            "The server's address is not valid: the configured URL is not a whole http or https \
             address. Correct it in the connection settings.",
        )
        .await;
    }

    #[tokio::test]
    async fn a_login_that_cannot_be_sent_is_not_blamed_on_the_server() {
        for (login, words) in [
            (
                Auth::Header {
                    name: String::new(),
                    value: "hunter2".to_owned(),
                },
                "The login could not be sent: its header name is empty or has a character that \
                 header names cannot have. Correct it in the connection settings.",
            ),
            (
                Auth::Bearer {
                    token: "hunter2\n".to_owned(),
                },
                "The login could not be sent: its value or token has a character, such as a line \
                 break, that cannot be sent. Correct it in the connection settings.",
            ),
        ] {
            assert_words("http://h:1/v1", login, "h:1", words).await;
        }
    }

    #[test]
    fn a_long_answer_is_quoted_in_part_and_whole_in_the_details() {
        let body = "word ".repeat(400);
        let client = ApiClient::new("http://h/v1", false, Auth::None);

        let failure = ReplyFailure::new(
            &client,
            &ApiError::HttpStatus {
                status: 500,
                body: body.clone(),
            },
        );

        assert!(failure.to_string().len() < 700, "{failure}");
        assert!(failure.details.contains(body.trim()), "{failure:?}");
    }
}
