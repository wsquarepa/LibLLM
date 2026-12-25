//! Full-text search across all stored messages.

pub mod query;

use rusqlite::types::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::search::query::CompiledQuery;
use adamantine_core::character::CharacterId;
use adamantine_core::session::{ParseRoleError, Role};

pub const DEFAULT_MAX_HITS: usize = 200;

/// The character the index puts before each matched span; the SQL passes it as `char(1)`.
pub const HIGHLIGHT_START: char = '\u{1}';
/// The character the index puts after each matched span; the SQL passes it as `char(2)`.
pub const HIGHLIGHT_END: char = '\u{2}';

/// One piece of a hit's text: a run the query matched, or the text between matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSegment {
    pub text: String,
    pub matched: bool,
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub session_id: String,
    pub session_name: String,
    pub message_id: i64,
    pub role: Role,
    /// The character recorded as the message's author, if any.
    pub speaker: Option<CharacterId>,
    pub timestamp: OffsetDateTime,
    /// At most 16 tokens around the best match, with `...` where the message was cut.
    pub snippet: Vec<HighlightSegment>,
    /// The whole message text.
    pub full_text: Vec<HighlightSegment>,
    /// The bm25 rank: lower is a better match.
    pub score: f64,
}

impl SearchHit {
    /// The byte offset in the stored message text where the first matched piece starts, or
    /// `None` when no piece matched. Ceiling: a highlight marker character that sat in the stored
    /// text before the match is dropped from [`full_text`](Self::full_text), so the offset is
    /// short by one byte for each.
    pub fn first_match_offset(&self) -> Option<usize> {
        let first_matched = self.full_text.iter().position(|segment| segment.matched)?;
        Some(
            self.full_text[..first_matched]
                .iter()
                .map(|segment| segment.text.len())
                .sum(),
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("database error")]
    Db(#[from] rusqlite::Error),
    #[error("the search after m: cannot be read: {0}")]
    InvalidMatch(String),
    #[error("message {message_id} of session {session_id} cannot be read")]
    CorruptRow {
        session_id: String,
        message_id: i64,
        #[source]
        source: CorruptColumn,
    },
}

/// The stored column of a [`SearchError::CorruptRow`] that does not parse.
#[derive(Debug, thiserror::Error)]
pub enum CorruptColumn {
    #[error("stored role is invalid")]
    Role(#[source] ParseRoleError),
    #[error("stored timestamp {value:?} is not RFC 3339")]
    Timestamp {
        value: String,
        #[source]
        source: time::error::Parse,
    },
}

/// Runs `query` against every stored message and returns at most `limit` hits, best first.
///
/// # Errors
///
/// [`SearchError::InvalidMatch`] when SQLite rejects the match expression,
/// [`SearchError::CorruptRow`] when a matched message's stored role or timestamp does not parse,
/// and [`SearchError::Db`] for any other database failure.
pub fn search(
    db: &crate::db::Database,
    query: &CompiledQuery,
    limit: usize,
) -> Result<Vec<SearchHit>, SearchError> {
    let result = adamantine_core::timed_result!(
        tracing::Level::DEBUG,
        "search.execute",
        terms = query.match_expr.as_str() ;
        { db.with_connection(|conn| run(conn, query, limit)) }
    );
    if let Ok(hits) = &result {
        tracing::debug!(hits = hits.len(), "search.hits");
    }
    result
}

/// The stored timestamp format: UTC to the whole second, as `now_iso8601` writes it, so text
/// order is time order.
const STORED_TIMESTAMP: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");

/// `bound` as text in the stored timestamp format that orders against stored timestamps as
/// `bound` orders against their instants. It is converted to UTC and rounded up to the whole
/// second, since a stored instant, being whole, is before a fractional bound exactly when it is
/// before the next whole second.
#[expect(
    clippy::expect_used,
    reason = "zero nanoseconds are always valid, and the format names only components a \
              date-time has, so formatting into a String cannot fail"
)]
fn stored_bound(bound: OffsetDateTime) -> String {
    let utc = bound.to_offset(time::UtcOffset::UTC);
    let whole = utc
        .replace_nanosecond(0)
        .expect("zero nanoseconds are valid");
    let rounded = if whole == utc {
        whole
    } else {
        whole.saturating_add(time::Duration::SECOND)
    };
    rounded
        .format(STORED_TIMESTAMP)
        .expect("a UTC date-time formats in the stored timestamp format")
}

fn run(
    conn: &rusqlite::Connection,
    query: &CompiledQuery,
    limit: usize,
) -> Result<Vec<SearchHit>, SearchError> {
    let mut params: Vec<Value> = vec![Value::Text(query.match_expr.clone())];
    let mut filters = String::new();

    if let Some(ids) = &query.session_ids {
        filters.push_str(" AND m.session_id IN (");
        for (i, id) in ids.iter().enumerate() {
            if i > 0 {
                filters.push_str(", ");
            }
            params.push(Value::Text(id.clone()));
            filters.push_str(&format!("?{}", params.len()));
        }
        filters.push(')');
    }

    if let Some(role) = &query.role {
        params.push(Value::Text(role.to_string()));
        filters.push_str(&format!(" AND m.role = ?{}", params.len()));
    }
    if let Some(before) = query.before {
        params.push(Value::Text(stored_bound(before)));
        filters.push_str(&format!(" AND m.timestamp < ?{}", params.len()));
    }
    if let Some(after) = query.after {
        params.push(Value::Text(stored_bound(after)));
        filters.push_str(&format!(" AND m.timestamp >= ?{}", params.len()));
    }

    let filter_join = if filters.is_empty() {
        ""
    } else {
        "JOIN messages m ON m.rowid = messages_fts.rowid"
    };

    // The limit may precede the lookups below because the foreign key and the index's triggers
    // give every indexed row its message and session. `CROSS JOIN` makes SQLite read the ranked
    // hits first, which keeps the order of equal scores.
    let sql = format!(
        "SELECT m.session_id, \
                COALESCE(s.custom_name, s.display_name), \
                m.id, \
                m.role, \
                m.timestamp, \
                m.speaker_id, \
                hit.snippet, \
                hit.full_text, \
                hit.score \
         FROM (SELECT messages_fts.rowid AS message_rowid, \
                      snippet(messages_fts, 0, char(1), char(2), '...', 16) AS snippet, \
                      highlight(messages_fts, 0, char(1), char(2)) AS full_text, \
                      bm25(messages_fts) AS score \
               FROM messages_fts {filter_join} \
               WHERE messages_fts MATCH ?1{filters} \
               ORDER BY bm25(messages_fts) LIMIT {limit}) hit \
         CROSS JOIN messages m ON m.rowid = hit.message_rowid \
         CROSS JOIN sessions s ON s.id = m.session_id \
         ORDER BY hit.score"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
        Ok(RawHit {
            session_id: row.get(0)?,
            session_name: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            message_id: row.get(2)?,
            role_raw: row.get(3)?,
            timestamp_raw: row.get(4)?,
            speaker: crate::db::read_optional_uuid(row, 5)?.map(CharacterId::from_uuid),
            snippet: row.get(6)?,
            full_text: row.get(7)?,
            score: row.get(8)?,
        })
    })?;

    rows.map(|row| row.map_err(match_or_db_error)?.into_hit())
        .collect()
}

struct RawHit {
    session_id: String,
    session_name: String,
    message_id: i64,
    role_raw: String,
    timestamp_raw: String,
    speaker: Option<CharacterId>,
    snippet: String,
    full_text: String,
    score: f64,
}

impl RawHit {
    /// The row as a hit, its snippet and full text split into segments at the index's highlight
    /// markers.
    ///
    /// # Errors
    ///
    /// [`SearchError::CorruptRow`] naming the session and message when the stored role or
    /// timestamp does not parse.
    fn into_hit(self) -> Result<SearchHit, SearchError> {
        let corrupt = |source| SearchError::CorruptRow {
            session_id: self.session_id.clone(),
            message_id: self.message_id,
            source,
        };
        let role: Role = self
            .role_raw
            .parse()
            .map_err(|source| corrupt(CorruptColumn::Role(source)))?;
        let timestamp = OffsetDateTime::parse(&self.timestamp_raw, &Rfc3339).map_err(|source| {
            corrupt(CorruptColumn::Timestamp {
                value: self.timestamp_raw.clone(),
                source,
            })
        })?;
        Ok(SearchHit {
            session_id: self.session_id,
            session_name: self.session_name,
            message_id: self.message_id,
            role,
            speaker: self.speaker,
            timestamp,
            snippet: parse_highlights(&self.snippet),
            full_text: parse_highlights(&self.full_text),
            score: self.score,
        })
    }
}

/// Splits text the index marked with [`HIGHLIGHT_START`] and [`HIGHLIGHT_END`] into segments,
/// dropping the markers and never yielding an empty segment.
///
/// A run is matched only once an END closes it. A marker character already present in the
/// stored text is dropped: a START followed by another START or by the end of the text, and an
/// END outside a matched run, leave their text unmatched. Ceiling: a stored marker cannot be
/// told from the index's own when it pairs with one. A stored START followed by a stored END
/// outside any match marks the text between them as a matched run that nothing matched, a
/// stored END inside a matched span (a phrase matched across it) ends the match early, and a
/// stored START inside one leaves the part before it unmatched.
fn parse_highlights(marked: &str) -> Vec<HighlightSegment> {
    let mut segments = Vec::new();
    let mut unmatched = String::new();
    let mut open_run: Option<String> = None;
    for c in marked.chars() {
        match c {
            HIGHLIGHT_START => {
                if let Some(stray) = open_run.replace(String::new()) {
                    unmatched.push_str(&stray);
                }
            }
            HIGHLIGHT_END => {
                if let Some(run) = open_run.take() {
                    push_segment(&mut segments, std::mem::take(&mut unmatched), false);
                    push_segment(&mut segments, run, true);
                }
            }
            other => match open_run.as_mut() {
                Some(run) => run.push(other),
                None => unmatched.push(other),
            },
        }
    }
    if let Some(stray) = open_run {
        unmatched.push_str(&stray);
    }
    push_segment(&mut segments, unmatched, false);
    segments
}

fn push_segment(segments: &mut Vec<HighlightSegment>, text: String, matched: bool) {
    if !text.is_empty() {
        segments.push(HighlightSegment { text, matched });
    }
}

/// The error of stepping the search statement. FTS5 parses the match expression only once the
/// scan starts, and reports a rejected one as a plain `SQLITE_ERROR` with no code of its own, so
/// that code while stepping is the match expression's. A statement that did not prepare (a
/// missing table or column) never reaches here and stays a database error.
fn match_or_db_error(err: rusqlite::Error) -> SearchError {
    if let rusqlite::Error::SqliteFailure(ref code, Some(ref msg)) = err
        && code.code == rusqlite::ErrorCode::Unknown
    {
        return SearchError::InvalidMatch(msg.clone());
    }
    SearchError::Db(err)
}

pub use adamantine_core::text::strip_terminal_controls;

#[cfg(test)]
mod executor_tests {
    use super::*;
    use crate::db::Database;

    fn seed() -> (Database, tempfile::NamedTempFile) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let db = Database::open(file.path(), None).unwrap();
        db.execute_batch(
            "INSERT INTO sessions (id, display_name, created_at, updated_at) \
             VALUES ('s1', 'feature-x', 'now', 'now')",
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO sessions (id, display_name, created_at, updated_at) \
             VALUES ('s2', 'log-pipeline', 'now', 'now')",
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp) \
             VALUES (0, 's1', NULL, NULL, 'user', 'remember to redact PII before sending', '2026-01-12T14:32:11Z')",
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp) \
             VALUES (1, 's1', 0, NULL, 'assistant', 'redaction working now', '2026-01-12T14:33:02Z')",
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp) \
             VALUES (0, 's2', NULL, NULL, 'user', 'PII redaction at sink', '2026-02-03T09:11:00Z')",
        )
        .unwrap();
        (db, file)
    }

    #[test]
    fn returns_hits_ordered_by_bm25() {
        let (db, _file) = seed();
        let q = query::compile("redact", &db).unwrap();
        let hits = search(&db, &q, DEFAULT_MAX_HITS).unwrap();
        assert_eq!(hits.len(), 3);
        assert!(hits[0].snippet.iter().any(|s| s.matched));
        assert!(hits[0].full_text.iter().any(|s| s.matched));
    }

    #[test]
    fn role_filter_excludes_other_roles() {
        let (db, _file) = seed();
        let q = query::compile("role:assistant redact", &db).unwrap();
        let hits = search(&db, &q, DEFAULT_MAX_HITS).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].role, Role::Assistant);
    }

    #[test]
    fn before_filter_is_exclusive() {
        let (db, _file) = seed();
        let q = query::compile("before:2026-02-01 redact", &db).unwrap();
        let hits = search(&db, &q, DEFAULT_MAX_HITS).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.session_id == "s1"));
    }

    #[test]
    fn a_date_bound_without_an_offset_is_midnight_utc() {
        let (db, _file) = seed();
        let hits = |text| {
            let q = query::compile(text, &db).unwrap();
            let mut ids: Vec<_> = search(&db, &q, DEFAULT_MAX_HITS)
                .unwrap()
                .into_iter()
                .map(|hit| (hit.session_id, hit.message_id))
                .collect();
            ids.sort();
            ids
        };

        assert_eq!(hits("before:2026-01-12 redact"), []);
        assert_eq!(
            hits("after:2026-01-12 before:2026-01-13 redact"),
            [("s1".to_owned(), 0), ("s1".to_owned(), 1)]
        );
        assert_eq!(hits("after:2026-02-03 redact"), [("s2".to_owned(), 0)]);
    }

    #[test]
    fn a_bound_with_an_offset_compares_as_the_instant_it_names() {
        let (db, _file) = seed();
        let count = |text| {
            let q = query::compile(text, &db).unwrap();
            search(&db, &q, DEFAULT_MAX_HITS).unwrap().len()
        };

        // 14:32:11Z and 14:33:02Z on 2026-01-12, and 09:11:00Z on 2026-02-03.
        assert_eq!(count("before:2026-01-12T16:33:00+02:00 redact"), 1);
        assert_eq!(count("before:2026-01-12T16:33:03+02:00 redact"), 2);
        assert_eq!(count("after:2026-01-12T09:33:00-05:00 redact"), 2);
        assert_eq!(count("after:2026-02-03T10:11:00+01:00 redact"), 1);
        assert_eq!(count("after:2026-02-03T10:11:01+01:00 redact"), 0);
    }

    #[test]
    fn a_fractional_bound_rounds_to_the_stored_whole_seconds() {
        let (db, _file) = seed();
        let count = |text| {
            let q = query::compile(text, &db).unwrap();
            search(&db, &q, DEFAULT_MAX_HITS).unwrap().len()
        };

        assert_eq!(count("before:2026-01-12T14:32:11.5Z redact"), 1);
        assert_eq!(
            count("after:2026-01-12T14:32:10.5Z before:2026-01-13 redact"),
            2
        );
        assert_eq!(
            count("after:2026-01-12T14:32:11.5Z before:2026-01-13 redact"),
            1
        );
    }

    #[test]
    fn a_renamed_session_is_found_and_shown_by_its_custom_name() {
        let (db, _file) = seed();
        db.rename_session("s1", "Quarterly review").unwrap();

        let by_custom = query::compile("session:quarterly redact", &db).unwrap();
        let hits = search(&db, &by_custom, DEFAULT_MAX_HITS).unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.session_id == "s1"));
        assert!(hits.iter().all(|h| h.session_name == "Quarterly review"));

        let by_derived = query::compile("session:feature redact", &db).unwrap();
        assert_eq!(search(&db, &by_derived, DEFAULT_MAX_HITS).unwrap().len(), 2);
    }

    #[test]
    fn limit_is_respected() {
        let (db, _file) = seed();
        let q = query::compile("redact", &db).unwrap();
        let hits = search(&db, &q, 1).unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn hits_a_filter_drops_take_no_place_in_the_limit() {
        let (db, _file) = seed();
        let best = query::compile("redact", &db).unwrap();
        assert_eq!(search(&db, &best, 1).unwrap()[0].role, Role::Assistant);

        let filtered = query::compile("role:user redact", &db).unwrap();
        assert_eq!(search(&db, &filtered, 1).unwrap()[0].role, Role::User);
    }

    #[test]
    fn a_deleted_session_takes_no_place_in_the_limit() {
        let (db, _file) = seed();
        let q = query::compile("redact", &db).unwrap();
        let best = search(&db, &q, 1).unwrap().remove(0).session_id;
        let kept = search(&db, &q, DEFAULT_MAX_HITS)
            .unwrap()
            .iter()
            .filter(|hit| hit.session_id != best)
            .count();
        db.delete_session(&best).unwrap();

        assert_eq!(search(&db, &q, kept).unwrap().len(), kept);
    }

    #[test]
    fn session_substring_filter_narrows_results() {
        let (db, _file) = seed();
        let q = query::compile("session:log redact", &db).unwrap();
        let hits = search(&db, &q, DEFAULT_MAX_HITS).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "s2");
    }

    #[test]
    fn combined_filters_apply_together() {
        let (db, _file) = seed();
        let q = query::compile("role:user before:2026-02-01 redact", &db).unwrap();
        let hits = search(&db, &q, DEFAULT_MAX_HITS).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "s1");
        assert_eq!(hits[0].role, Role::User);
    }

    #[test]
    fn malformed_match_expression_returns_invalid_match() {
        let (db, _file) = seed();
        let q = query::compile("m:(((", &db).unwrap();
        let err = search(&db, &q, DEFAULT_MAX_HITS).unwrap_err();
        assert!(
            matches!(err, SearchError::InvalidMatch(_)),
            "expected InvalidMatch, got {err:?}"
        );
    }
}
