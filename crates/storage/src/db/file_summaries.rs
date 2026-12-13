//! CRUD for the `file_summaries` table: per-session cached LLM summaries of
//! attached file snapshots.

use rusqlite::{Connection, OptionalExtension, params};

use super::Database;
use crate::error::{DbError, Result};
use adamantine_core::files::{content_hash_hex, is_snapshot, snapshot_inner_text};
use adamantine_core::session::now_iso8601;

pub use adamantine_core::files::FileSummaryStatus;

/// Row shape returned by `lookup`.
#[derive(Debug, Clone)]
pub struct FileSummaryRow {
    pub basename: String,
    pub summary: String,
    pub status: FileSummaryStatus,
    /// When the row last changed, as an RFC 3339 UTC timestamp.
    pub updated_at: String,
}

/// Insert a new `pending` row. If a row already exists for
/// `(session_id, content_hash)`, leaves it untouched and returns `Ok(false)`.
/// Returns `Ok(true)` when a new row was created.
///
/// A free function, as is [`lookup`], because the CLI integration tests call both on a bare
/// connection.
pub fn insert_pending(
    conn: &Connection,
    session_id: &str,
    content_hash: &str,
    basename: &str,
) -> Result<bool> {
    let now = now_iso8601();
    let changes = conn
        .execute(
            "INSERT OR IGNORE INTO file_summaries
             (session_id, content_hash, basename, summary, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, '', 'pending', ?4, ?4)",
            params![session_id, content_hash, basename, now],
        )
        .map_err(|source| DbError::Query {
            context: "failed to insert file_summaries row".to_owned(),
            source,
        })?;
    let inserted = changes == 1;
    if inserted {
        tracing::debug!(
            session_id = %session_id,
            content_hash = %content_hash,
            basename = %basename,
            "db.file_summaries.insert_pending"
        );
    }
    Ok(inserted)
}

/// Copies into `fork_id` the `done` and `failed` rows of `source_id` for the file snapshots
/// `fork_id` holds. A `pending` row is left out, since nothing in the fork would resolve it.
pub(crate) fn copy_for_fork(conn: &Connection, source_id: &str, fork_id: &str) -> Result<()> {
    let query_error = |source| DbError::Query {
        context: format!("failed to copy the file summaries of session {source_id}"),
        source,
    };
    let mut contents = conn
        .prepare("SELECT content FROM messages WHERE session_id = ?1 AND role = 'system'")
        .map_err(query_error)?;
    let hashes = contents
        .query_map(params![fork_id], |row| row.get::<_, String>(0))
        .map_err(query_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(query_error)?
        .into_iter()
        .filter(|content| is_snapshot(content))
        .map(|content| content_hash_hex(snapshot_inner_text(&content).as_bytes()));
    let mut copy = conn
        .prepare(
            "INSERT OR IGNORE INTO file_summaries
             (session_id, content_hash, basename, summary, status, created_at, updated_at)
             SELECT ?1, content_hash, basename, summary, status, created_at, updated_at
             FROM file_summaries
             WHERE session_id = ?2 AND content_hash = ?3 AND status != 'pending'",
        )
        .map_err(query_error)?;
    for hash in hashes {
        copy.execute(params![fork_id, source_id, hash])
            .map_err(query_error)?;
    }
    Ok(())
}

/// Fetch a single row. Returns `Ok(None)` if absent.
pub fn lookup(
    conn: &Connection,
    session_id: &str,
    content_hash: &str,
) -> Result<Option<FileSummaryRow>> {
    let row = conn
        .query_row(
            "SELECT basename, summary, status, updated_at
             FROM file_summaries
             WHERE session_id = ?1 AND content_hash = ?2",
            params![session_id, content_hash],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|source| DbError::Query {
            context: "failed to lookup file_summaries row".to_owned(),
            source,
        })?;
    match row {
        None => Ok(None),
        Some((basename, summary, status, updated_at)) => {
            let status = FileSummaryStatus::parse(&status).map_err(|e| DbError::Query {
                context: format!("invalid file_summaries.status value: {e}"),
                source: rusqlite::Error::InvalidColumnType(
                    2,
                    status.clone(),
                    rusqlite::types::Type::Text,
                ),
            })?;
            Ok(Some(FileSummaryRow {
                basename,
                summary,
                status,
                updated_at,
            }))
        }
    }
}

impl Database {
    /// The stored summary of the file whose text hashes to `content_hash` in session
    /// `session_id`, or `None` when it has none. See [`lookup`].
    pub fn file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
    ) -> Result<Option<FileSummaryRow>> {
        lookup(&self.conn, session_id, content_hash)
    }

    /// As [`insert_pending`].
    pub fn insert_pending_file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
        basename: &str,
    ) -> Result<bool> {
        insert_pending(&self.conn, session_id, content_hash, basename)
    }

    /// Transition a row to `done` with the given summary text. Returns the number
    /// of rows affected (0 if the row was deleted by a cascading session delete).
    pub fn set_file_summary_done(
        &self,
        session_id: &str,
        content_hash: &str,
        summary: &str,
    ) -> Result<usize> {
        let now = now_iso8601();
        let n = self
            .conn
            .execute(
                "UPDATE file_summaries
                 SET summary = ?1, status = 'done', updated_at = ?2
                 WHERE session_id = ?3 AND content_hash = ?4",
                params![summary, now, session_id, content_hash],
            )
            .map_err(|source| DbError::Query {
                context: "failed to set file_summaries done".to_owned(),
                source,
            })?;
        if n == 1 {
            tracing::debug!(
                session_id = %session_id,
                content_hash = %content_hash,
                summary_bytes = summary.len(),
                "db.file_summaries.set_done"
            );
        } else if n == 0 {
            tracing::warn!(
                session_id = %session_id,
                content_hash = %content_hash,
                "db.file_summaries.set_done.row_missing"
            );
        }
        Ok(n)
    }

    /// Transition a row to `failed`, keeping `reason` in its `summary` column, which holds the
    /// summary only while the row is `done`. Returns the number of rows affected.
    pub fn set_file_summary_failed(
        &self,
        session_id: &str,
        content_hash: &str,
        reason: &str,
    ) -> Result<usize> {
        let now = now_iso8601();
        let n = self
            .conn
            .execute(
                "UPDATE file_summaries
                 SET summary = ?1, status = 'failed', updated_at = ?2
                 WHERE session_id = ?3 AND content_hash = ?4",
                params![reason, now, session_id, content_hash],
            )
            .map_err(|source| DbError::Query {
                context: "failed to set file_summaries failed".to_owned(),
                source,
            })?;
        if n == 1 {
            tracing::debug!(
                session_id = %session_id,
                content_hash = %content_hash,
                "db.file_summaries.set_failed"
            );
        } else if n == 0 {
            tracing::warn!(
                session_id = %session_id,
                content_hash = %content_hash,
                "db.file_summaries.set_failed.row_missing"
            );
        }
        Ok(n)
    }

    /// Transition a row to `failed` with `reason`, but only while it is still `pending`, for a
    /// waiter that gives up on a summary somebody else is making and must not overwrite the result
    /// that lands meanwhile. Returns the number of rows affected.
    pub fn fail_pending_file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
        reason: &str,
    ) -> Result<usize> {
        let now = now_iso8601();
        let n = self
            .conn
            .execute(
                "UPDATE file_summaries
                 SET summary = ?1, status = 'failed', updated_at = ?2
                 WHERE session_id = ?3 AND content_hash = ?4 AND status = 'pending'",
                params![reason, now, session_id, content_hash],
            )
            .map_err(|source| DbError::Query {
                context: "failed to fail pending file_summaries row".to_owned(),
                source,
            })?;
        tracing::debug!(
            session_id = %session_id,
            content_hash = %content_hash,
            failed = n,
            "db.file_summaries.fail_pending"
        );
        Ok(n)
    }

    /// Deletes the row when it is still `pending`, as a cancelled summary leaves nothing behind.
    /// Returns the number of rows deleted.
    pub fn delete_pending_file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
    ) -> Result<usize> {
        let n = self
            .conn
            .execute(
                "DELETE FROM file_summaries
                 WHERE session_id = ?1 AND content_hash = ?2 AND status = 'pending'",
                params![session_id, content_hash],
            )
            .map_err(|source| DbError::Query {
                context: "failed to delete pending file_summaries row".to_owned(),
                source,
            })?;
        tracing::debug!(
            session_id = %session_id,
            content_hash = %content_hash,
            deleted = n,
            "db.file_summaries.delete_pending"
        );
        Ok(n)
    }

    /// Deletes the row when it is still `pending` and last changed at `updated_at`, as the summarizer
    /// taking over an abandoned row read it, so that of two summarizers taking over the same row only
    /// the first deletes it. Returns the number of rows deleted.
    pub fn delete_abandoned_file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
        updated_at: &str,
    ) -> Result<usize> {
        let n = self
            .conn
            .execute(
                "DELETE FROM file_summaries
                 WHERE session_id = ?1 AND content_hash = ?2 AND status = 'pending'
                   AND updated_at = ?3",
                params![session_id, content_hash, updated_at],
            )
            .map_err(|source| DbError::Query {
                context: "failed to delete abandoned file_summaries row".to_owned(),
                source,
            })?;
        tracing::debug!(
            session_id = %session_id,
            content_hash = %content_hash,
            deleted = n,
            "db.file_summaries.delete_abandoned"
        );
        Ok(n)
    }

    /// Deletes the row when it is `done` or `failed`, so that a new summary can be asked for. A
    /// `pending` row is left to whoever is making it. Returns the number of rows deleted.
    pub fn delete_settled_file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
    ) -> Result<usize> {
        let n = self
            .conn
            .execute(
                "DELETE FROM file_summaries
                 WHERE session_id = ?1 AND content_hash = ?2 AND status != 'pending'",
                params![session_id, content_hash],
            )
            .map_err(|source| DbError::Query {
                context: "failed to delete settled file_summaries row".to_owned(),
                source,
            })?;
        tracing::debug!(
            session_id = %session_id,
            content_hash = %content_hash,
            deleted = n,
            "db.file_summaries.delete_settled"
        );
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Database {
        let db = Database::in_memory();
        db.conn()
            .execute(
                "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
                [],
            )
            .unwrap();
        db
    }

    #[test]
    fn insert_pending_creates_row() {
        let db = setup();
        let inserted = db
            .insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();
        assert!(inserted);

        let row = db.file_summary("s1", "hash1").unwrap().unwrap();
        assert_eq!(row.basename, "a.md");
        assert_eq!(row.summary, "");
        assert_eq!(row.status, FileSummaryStatus::Pending);
    }

    #[test]
    fn fail_pending_fails_only_a_pending_row() {
        let db = setup();
        db.insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();
        assert_eq!(
            db.fail_pending_file_summary("s1", "hash1", "why").unwrap(),
            1
        );
        let row = db.file_summary("s1", "hash1").unwrap().unwrap();
        assert_eq!(
            (row.status, row.summary),
            (FileSummaryStatus::Failed, "why".to_owned())
        );

        db.insert_pending_file_summary("s1", "hash2", "b.md")
            .unwrap();
        db.set_file_summary_done("s1", "hash2", "text").unwrap();
        assert_eq!(
            db.fail_pending_file_summary("s1", "hash2", "why").unwrap(),
            0
        );
        let row = db.file_summary("s1", "hash2").unwrap().unwrap();
        assert_eq!(
            (row.status, row.summary),
            (FileSummaryStatus::Done, "text".to_owned())
        );
    }

    #[test]
    fn insert_pending_is_idempotent() {
        let db = setup();
        assert!(
            db.insert_pending_file_summary("s1", "hash1", "a.md")
                .unwrap()
        );
        assert!(
            !db.insert_pending_file_summary("s1", "hash1", "a.md")
                .unwrap()
        );

        let count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM file_summaries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn set_done_transitions_pending_row() {
        let db = setup();
        db.insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();
        let n = db
            .set_file_summary_done("s1", "hash1", "summary text")
            .unwrap();
        assert_eq!(n, 1);

        let row = db.file_summary("s1", "hash1").unwrap().unwrap();
        assert_eq!(row.status, FileSummaryStatus::Done);
        assert_eq!(row.summary, "summary text");
    }

    #[test]
    fn set_failed_keeps_the_reason_in_place_of_the_summary() {
        let db = setup();
        db.insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();
        db.set_file_summary_done("s1", "hash1", "old summary")
            .unwrap();
        let n = db
            .set_file_summary_failed("s1", "hash1", "Too large to summarize")
            .unwrap();
        assert_eq!(n, 1);

        let row = db.file_summary("s1", "hash1").unwrap().unwrap();
        assert_eq!(row.status, FileSummaryStatus::Failed);
        assert_eq!(row.summary, "Too large to summarize");
    }

    #[test]
    fn delete_pending_leaves_resolved_rows() {
        let db = setup();
        db.insert_pending_file_summary("s1", "pending", "a.md")
            .unwrap();
        db.insert_pending_file_summary("s1", "done", "b.md")
            .unwrap();
        db.set_file_summary_done("s1", "done", "summary").unwrap();

        assert_eq!(db.delete_pending_file_summary("s1", "pending").unwrap(), 1);
        assert_eq!(db.delete_pending_file_summary("s1", "done").unwrap(), 0);

        assert!(db.file_summary("s1", "pending").unwrap().is_none());
        assert!(db.file_summary("s1", "done").unwrap().is_some());
    }

    #[test]
    fn delete_abandoned_deletes_only_the_pending_row_as_it_was_read() {
        let db = setup();
        db.insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();
        db.conn()
            .execute(
                "UPDATE file_summaries SET updated_at = '2000-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        let seen = db.file_summary("s1", "hash1").unwrap().unwrap().updated_at;
        assert_eq!(
            db.delete_abandoned_file_summary("s1", "hash1", &seen)
                .unwrap(),
            1
        );

        db.insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();
        assert_eq!(
            db.delete_abandoned_file_summary("s1", "hash1", &seen)
                .unwrap(),
            0
        );
        assert!(db.file_summary("s1", "hash1").unwrap().is_some());

        db.insert_pending_file_summary("s1", "hash2", "b.md")
            .unwrap();
        db.set_file_summary_done("s1", "hash2", "text").unwrap();
        let done = db.file_summary("s1", "hash2").unwrap().unwrap().updated_at;
        assert_eq!(
            db.delete_abandoned_file_summary("s1", "hash2", &done)
                .unwrap(),
            0
        );
    }

    #[test]
    fn lookup_returns_none_for_missing_row() {
        let db = setup();
        assert!(db.file_summary("s1", "nope").unwrap().is_none());
    }

    #[test]
    fn lookup_scoped_to_session_id() {
        let db = setup();
        db.conn()
            .execute(
                "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s2', 'now', 'now')",
                [],
            )
            .unwrap();
        db.insert_pending_file_summary("s1", "hash1", "a.md")
            .unwrap();

        assert!(db.file_summary("s2", "hash1").unwrap().is_none());
        assert!(db.file_summary("s1", "hash1").unwrap().is_some());
    }
}
