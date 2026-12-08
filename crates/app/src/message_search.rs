//! Message search as the desktop app shows it: the query compiled and run over every stored
//! message, each hit named with its author.

use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::search::query::{self, CompileError};
use adamantine_storage::search::{self, DEFAULT_MAX_HITS, SearchError};

use crate::message_header::{AuthoredHit, authored_hits};

/// What a search found.
#[derive(Debug)]
pub enum Found {
    /// At most [`DEFAULT_MAX_HITS`] hits, best first, each with its author.
    Hits(Vec<AuthoredHit>),
    /// The query cannot be searched, for the reason given: it is empty, a filter or date is
    /// malformed, a `session:` filter names no stored session, or the index rejects the match
    /// expression.
    Invalid(String),
}

/// A search that the store could not run.
#[derive(Debug, thiserror::Error)]
pub enum MessageSearchError {
    #[error("the sessions a session filter names could not be read")]
    SessionLookup(#[source] DbError),
    #[error("the messages could not be searched")]
    Search(#[source] SearchError),
    #[error("the author of a hit could not be read")]
    Author(#[source] DbError),
}

/// Searches every stored message of `db` for the raw query `query`, in the query language of
/// `admc search`, and names each hit's author as the message header names it.
///
/// # Errors
///
/// [`MessageSearchError::SessionLookup`] when the sessions a `session:` filter is matched against
/// cannot be read, [`MessageSearchError::Search`] when the index cannot be searched or a matched
/// row cannot be read, and [`MessageSearchError::Author`] when a hit's session or names cannot be
/// read, as [`authored_hits`] fails. A query that cannot be searched is [`Found::Invalid`].
pub fn search_messages(db: &Database, query: &str) -> Result<Found, MessageSearchError> {
    let compiled = match query::compile(query, db) {
        Ok(compiled) => compiled,
        Err(CompileError::Query(error)) => return Ok(Found::Invalid(error.to_string())),
        Err(CompileError::SessionLookup(error)) => {
            return Err(MessageSearchError::SessionLookup(error));
        }
    };
    match search::search(db, &compiled, DEFAULT_MAX_HITS) {
        Ok(hits) => authored_hits(db, hits)
            .map(Found::Hits)
            .map_err(MessageSearchError::Author),
        Err(error @ SearchError::InvalidMatch(_)) => Ok(Found::Invalid(error.to_string())),
        Err(error) => Err(MessageSearchError::Search(error)),
    }
}
