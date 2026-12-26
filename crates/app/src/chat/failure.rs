//! Why a request did not complete, and for a reply's request the words the desktop app and `admc`
//! show.

use std::error::Error;
use std::io;

use adamantine_core::text::truncate_bytes_with_ellipsis;
use adamantine_protocol::ApiError;
use adamantine_protocol::client::{ApiClient, AuthError};
use adamantine_protocol::error::user_text;

use crate::settings::{API_URL_ENV, AUTH_BEARER_TOKEN_ENV, AUTH_HEADER_VALUE_ENV};

/// How much of what the server said about its failure the words quote.
const MAX_QUOTED_BYTES: usize = 500;

/// A request that did not complete. [`ReplyFailure::words`] says what happened and then what to do
/// about it, leading with what the server said, because the desktop app cuts the words to two
/// lines. It names the address only where what to do is about the address or the connection to it,
/// and never what authenticates the request; [`ReplyFailure::described`] is the whole account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyFailure {
    pub kind: FailureKind,
    /// Where the request went, as [`ApiClient::shown_completions_url`] renders it.
    pub url: String,
    url_setting: UrlSetting,
    /// The error with its causes and the server's answer as they came, for who wants to look
    /// further than the words. It can quote the chat, so it is never logged.
    pub details: String,
}

/// The program that shows a failure, whose words say where its user changes a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrontEnd {
    DesktopApp,
    Admc,
}

/// The setting that says where a request goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlSetting {
    Api,
    SummaryApi,
}

impl UrlSetting {
    /// The title of its row in Settings.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Api => "API URL",
            Self::SummaryApi => "Summary API URL",
        }
    }

    /// Where the user of `front_end` changes it, to follow its title.
    fn place(self, front_end: FrontEnd) -> String {
        match (front_end, self) {
            (FrontEnd::DesktopApp, Self::Api) => CONNECTION_PAGE.to_owned(),
            (FrontEnd::DesktopApp, Self::SummaryApi) => {
                "in Settings \u{203a} Generation".to_owned()
            }
            (FrontEnd::Admc, Self::Api) => {
                format!("(--api-url, {API_URL_ENV}, or api_url in config.toml)")
            }
            (FrontEnd::Admc, Self::SummaryApi) => {
                "(api_url under [summarization] in config.toml)".to_owned()
            }
        }
    }
}

const CONNECTION_PAGE: &str = "in Settings \u{203a} Connection";

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureKind {
    /// The authentication cannot be sent for its header name, so nothing was.
    LoginHeaderName,
    /// The authentication cannot be sent for its header value or bearer token, so nothing was.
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
    /// What the server sent is not what the request asks for.
    Unreadable,
}

impl ReplyFailure {
    /// The failure of a completion request of `client` that ended in `error`.
    pub(crate) fn new(client: &ApiClient, error: &ApiError) -> Self {
        Self {
            kind: kind(error),
            url: client.shown_completions_url(),
            url_setting: UrlSetting::Api,
            details: user_text(error),
        }
    }

    /// The failure of a request that went to the summary API URL, which is set apart from the
    /// one replies go to.
    pub(crate) fn of_summary_url(client: &ApiClient, error: &ApiError) -> Self {
        Self {
            url_setting: UrlSetting::SummaryApi,
            ..Self::new(client, error)
        }
    }

    /// What happened and what the user of `front_end` can do about it.
    pub fn words(&self, front_end: FrontEnd) -> String {
        let url = &self.url;
        let title = self.url_setting.title();
        let place = self.url_setting.place(front_end);
        let auth_place = |admc: String| match front_end {
            FrontEnd::DesktopApp => CONNECTION_PAGE.to_owned(),
            FrontEnd::Admc => format!("({admc} under [auth] in config.toml)"),
        };
        match &self.kind {
            FailureKind::LoginHeaderName => format!(
                "Authentication could not be sent: its header name is empty or has a character \
                 that header names cannot have. Correct it {}.",
                auth_place("--auth-header-name, or name".to_owned())
            ),
            FailureKind::LoginValue => format!(
                "Authentication could not be sent: its value or token has a character, such as a \
                 line break, that cannot be sent. Correct it {}.",
                auth_place(format!(
                    "{AUTH_HEADER_VALUE_ENV} or {AUTH_BEARER_TOKEN_ENV}, or value or token"
                ))
            ),
            FailureKind::NotAnAddress => format!(
                "The {title} is not valid: {url} is not a whole http or https address. Correct it \
                 {place}."
            ),
            FailureKind::NothingListening => format!(
                "Could not reach the server: nothing is running at {url}. Start the server, or \
                 correct the {title} {place}."
            ),
            FailureKind::NotSecure => format!(
                "Could not make a secure connection to {url}. Check that the server uses https \
                 and that its certificate is valid."
            ),
            FailureKind::NoAnswer => format!(
                "Could not reach the server: no answer from {url}. Check the {title} {place} and \
                 your network connection."
            ),
            FailureKind::Refused { status, said } => {
                let happened = if said.is_empty() {
                    format!("The server answered with HTTP status {status}.")
                } else {
                    format!("The server failed{}", because(said))
                };
                match status {
                    401 | 403 => format!(
                        "{happened} Check Authentication {}.",
                        auth_place(
                            "--auth-type, the ADAMANTINE_AUTH_ variables, or type".to_owned()
                        )
                    ),
                    404 | 405 => format!("{happened} Correct the {title} {place}."),
                    429 | 503 => format!("{happened} Wait a moment, then try again."),
                    _ => happened,
                }
            }
            FailureKind::ServerError { said } => {
                format!("The server stopped with an error{}", because(said))
            }
            FailureKind::ConnectionLost => format!(
                "The connection was lost before the reply ended. Check that the server at {url} \
                 is still running, then try again."
            ),
            FailureKind::Unreadable => format!(
                "The server's answer could not be read. Correct the {title} {place}: {url} must \
                 be that of a completions API."
            ),
        }
    }

    /// Whether what sets the failure right is changed on the Connection page of the desktop app's
    /// Settings, which its [`words`](Self::words) then name. The address of a failed summary request
    /// is not: that one is on the Generation page.
    pub fn is_set_right_in_connection_settings(&self) -> bool {
        match self.kind {
            FailureKind::LoginHeaderName
            | FailureKind::LoginValue
            | FailureKind::Refused {
                status: 401 | 403, ..
            } => true,
            FailureKind::NotAnAddress
            | FailureKind::NothingListening
            | FailureKind::NoAnswer
            | FailureKind::Unreadable
            | FailureKind::Refused {
                status: 404 | 405, ..
            } => self.url_setting == UrlSetting::Api,
            FailureKind::NotSecure
            | FailureKind::Refused { .. }
            | FailureKind::ServerError { .. }
            | FailureKind::ConnectionLost => false,
        }
    }

    /// The words, followed for a refused request by a line with its status and address, which
    /// the words leave out. For where no line has to be kept short.
    pub fn described(&self, front_end: FrontEnd) -> String {
        let words = self.words(front_end);
        match &self.kind {
            FailureKind::Refused { status, .. } => {
                format!("{words}\nHTTP status {status} from {}", self.url)
            }
            _ => words,
        }
    }
}

/// What went wrong with a request that ended in `error`. Once connected, running out of time or a
/// body that does not decode counts as a lost connection, which both mean for a streamed reply.
pub(crate) fn kind(error: &ApiError) -> FailureKind {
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
fn refusal_words(body: &str) -> String {
    quoted(&refusal_reason(body))
}

/// The reason in the body of a refusal: in JSON, the first string among the whole body,
/// `error.message`, `error`, `message` and `detail`, else each `msg` of a `detail` list, and empty
/// for any other JSON. A body that is not JSON is the reason itself, unless it is a web page.
fn refusal_reason(body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(json) => [
            &json,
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

/// The end of a sentence that gives what the server `said` as its reason.
fn because(said: &str) -> String {
    match said {
        "" => ".".to_owned(),
        said if said.ends_with(['.', '!', '?', '\u{2026}']) => format!(": {said}"),
        said => format!(": {said}."),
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
            failure
                .words(FrontEnd::DesktopApp)
                .replace(address, "ADDRESS"),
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
                "The server failed: Out of memory.",
            ),
            (
                refusal(401, "no key"),
                "The server failed: no key. Check Authentication in Settings \u{203a} Connection.",
            ),
            (
                refusal(404, "<html><body>Not here</body></html>"),
                "The server answered with HTTP status 404. Correct the API URL in Settings \u{203a} \
                 Connection.",
            ),
            (
                refusal(503, ""),
                "The server answered with HTTP status 503. Wait a moment, then try again.",
            ),
            (
                refusal(429, "Too busy!"),
                "The server failed: Too busy! Wait a moment, then try again.",
            ),
            (
                format!("{OK}{TEXT}data: {{\"error\":{{\"message\":\"Model disconnected\"}}}}\n\n"),
                "The server stopped with an error: Model disconnected.",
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
                "The server's answer could not be read. Correct the API URL in Settings \u{203a} \
                 Connection: http://ADDRESS/v1/completions must be that of a completions API.",
            ),
            (
                format!("{OK}data: not json\n\n"),
                "The server's answer could not be read. Correct the API URL in Settings \u{203a} \
                 Connection: http://ADDRESS/v1/completions must be that of a completions API.",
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
             Start the server, or correct the API URL in Settings \u{203a} Connection.",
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
            "The API URL is not valid: the configured URL is not a whole http or https address. \
             Correct it in Settings \u{203a} Connection.",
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
                "Authentication could not be sent: its header name is empty or has a character \
                 that header names cannot have. Correct it in Settings \u{203a} Connection.",
            ),
            (
                Auth::Bearer {
                    token: "hunter2\n".to_owned(),
                },
                "Authentication could not be sent: its value or token has a character, such as a \
                 line break, that cannot be sent. Correct it in Settings \u{203a} Connection.",
            ),
        ] {
            assert_words("http://h:1/v1", login, "h:1", words).await;
        }
    }

    #[test]
    fn the_address_and_status_of_a_refusal_follow_the_words_in_the_full_account() {
        let client = ApiClient::new("http://h/v1", false, Auth::None);
        let failure = ReplyFailure::new(
            &client,
            &ApiError::HttpStatus {
                status: 500,
                body: "Out of memory".to_owned(),
            },
        );

        assert_eq!(
            failure.described(FrontEnd::DesktopApp),
            "The server failed: Out of memory.\nHTTP status 500 from http://h/v1/completions"
        );
    }

    #[test]
    fn a_failed_summary_request_names_the_setting_its_address_came_from() {
        let client = ApiClient::new("http://s/v1", false, Auth::None);
        let failure = |status| {
            ReplyFailure::of_summary_url(
                &client,
                &ApiError::HttpStatus {
                    status,
                    body: String::new(),
                },
            )
            .words(FrontEnd::DesktopApp)
        };

        assert_eq!(
            failure(404),
            "The server answered with HTTP status 404. Correct the Summary API URL in Settings \
             \u{203a} Generation."
        );
        assert_eq!(
            failure(401),
            "The server answered with HTTP status 401. Check Authentication in Settings \u{203a} \
             Connection."
        );
    }

    #[test]
    fn a_failure_is_set_right_in_connection_settings_exactly_when_its_words_say_so() {
        let refused = |status| FailureKind::Refused {
            status,
            said: "No".to_owned(),
        };
        let kinds = [
            FailureKind::LoginHeaderName,
            FailureKind::LoginValue,
            FailureKind::NotAnAddress,
            FailureKind::NothingListening,
            FailureKind::NotSecure,
            FailureKind::NoAnswer,
            FailureKind::ServerError {
                said: "No".to_owned(),
            },
            FailureKind::ConnectionLost,
            FailureKind::Unreadable,
        ];
        for kind in kinds.into_iter().chain((100..600).map(refused)) {
            for url_setting in [UrlSetting::Api, UrlSetting::SummaryApi] {
                let failure = ReplyFailure {
                    kind: kind.clone(),
                    url: "http://h/v1/completions".to_owned(),
                    url_setting,
                    details: String::new(),
                };
                let words = failure.words(FrontEnd::DesktopApp);
                assert_eq!(
                    failure.is_set_right_in_connection_settings(),
                    words.contains("Settings \u{203a} Connection"),
                    "{failure:?}: {words}"
                );
            }
        }
    }

    #[test]
    fn a_refusal_gives_the_string_a_server_puts_its_reason_in_and_quotes_no_other_json() {
        for (body, said) in [
            (r#""Not found""#, "Not found"),
            (r#"{"error":{"message":"Not found"}}"#, "Not found"),
            (r#"{"error":"Not found"}"#, "Not found"),
            (r#"{"message":"Not found"}"#, "Not found"),
            (r#"{"detail":"Not found"}"#, "Not found"),
            (
                r#"{"detail":[{"msg":"field required"},{"msg":"not a number"}]}"#,
                "field required; not a number",
            ),
            (r#"{"detail":[]}"#, ""),
            (r#"{"status":"down"}"#, ""),
            ("Not found", "Not found"),
        ] {
            assert_eq!(refusal_words(body), said, "{body}");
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

        let words = failure.words(FrontEnd::DesktopApp);
        assert!(words.len() < 700, "{words}");
        assert!(failure.details.contains(body.trim()), "{failure:?}");
    }

    #[test]
    fn admc_is_told_the_key_and_the_flag_or_variable_of_a_setting_and_no_window() {
        let client = ApiClient::new("http://h/v1", false, Auth::None);
        let refused = |status| ApiError::HttpStatus {
            status,
            body: "No".to_owned(),
        };
        for (failure, words) in [
            (
                ReplyFailure::new(&client, &refused(401)),
                "The server failed: No. Check Authentication (--auth-type, the ADAMANTINE_AUTH_ \
                 variables, or type under [auth] in config.toml).",
            ),
            (
                ReplyFailure::new(&client, &refused(404)),
                "The server failed: No. Correct the API URL (--api-url, ADAMANTINE_API_URL, or \
                 api_url in config.toml).",
            ),
            (
                ReplyFailure::of_summary_url(&client, &refused(404)),
                "The server failed: No. Correct the Summary API URL (api_url under \
                 [summarization] in config.toml).",
            ),
        ] {
            assert_eq!(failure.words(FrontEnd::Admc), words);
        }
    }
}
