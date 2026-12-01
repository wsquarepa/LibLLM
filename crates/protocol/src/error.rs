//! Typed error type for the protocol layer.

use crate::client::AuthError;

/// All errors produced by the protocol layer (HTTP client, tokenizer, summarizer).
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// A reqwest transport, connection, or response-parse error. Its causes say why, such as a
    /// refused connection, so show it with its source chain.
    ///
    /// Built only by `From`, which redacts secrets in the request URL (query values, userinfo)
    /// before either `Display` or `Debug` can show them.
    #[error("HTTP request failed")]
    Request(#[source] reqwest::Error),

    /// Authentication configuration could not be applied to the request.
    #[error(transparent)]
    Auth(#[from] AuthError),

    /// The server returned a non-2xx HTTP status. `body` is at most a bounded excerpt of the
    /// response, ending in a bracketed note when it was cut, and empty for tokenizer requests.
    #[error("API returned {status}: {body}")]
    HttpStatus { status: u16, body: String },

    /// A required field was absent from a successful server response.
    #[error("{endpoint} response missing `{field}`")]
    MissingField {
        endpoint: &'static str,
        field: &'static str,
    },

    /// An I/O error writing to the output stream during streaming completion.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// A server probe timed out (used during tokenizer backend selection).
    #[error("{0}")]
    Timeout(String),
}

impl From<reqwest::Error> for ApiError {
    fn from(error: reqwest::Error) -> Self {
        ApiError::Request(crate::redact::redact_request_url(error))
    }
}

/// Convenience alias used throughout the protocol crate.
pub type Result<T> = std::result::Result<T, ApiError>;
