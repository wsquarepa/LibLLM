//! Typed error type for the protocol layer.

use std::error::Error;

use adamantine_core::text::error_chain;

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
    ///
    /// `Display` names the status alone, because a server can echo the request (chat text, file
    /// content) into its body and error chains reach log fields; [`user_text`] adds the body
    /// where the user reads it.
    #[error("API returned {status}")]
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

    /// The server's tokenizer was required but did not answer the startup probe, so the counter
    /// can only estimate.
    #[error("the server tokenizer is unavailable")]
    TokenizerUnavailable,
}

impl From<reqwest::Error> for ApiError {
    fn from(error: reqwest::Error) -> Self {
        ApiError::Request(crate::redact::redact_request_url(error))
    }
}

/// `error` with its causes as [`error_chain`] renders them, followed by the server's body
/// excerpt when a cause is [`ApiError::HttpStatus`] with a non-empty body. For text the user
/// reads; a log field takes [`error_chain`], which leaves the body out.
pub fn user_text(error: &(dyn Error + 'static)) -> String {
    let chain = error_chain(error);
    let body = std::iter::successors(Some(error), |&cause| cause.source()).find_map(|cause| {
        match cause.downcast_ref::<ApiError>() {
            Some(ApiError::HttpStatus { body, .. }) if !body.is_empty() => Some(body),
            _ => None,
        }
    });
    match body {
        Some(body) => format!("{chain}: {body}"),
        None => chain,
    }
}

/// Convenience alias used throughout the protocol crate.
pub type Result<T> = std::result::Result<T, ApiError>;
