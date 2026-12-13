//! The `file_summaries` table: how the last attempt at summarizing each attached file ended, per
//! session and by the hash of the file's text.

use rusqlite::types::Type;
use rusqlite::{Connection, Error as SqlError, OptionalExtension, params};

use super::Database;
use crate::error::{Result, query_error};
use adamantine_core::files::{FileSummary, content_hash_hex, is_snapshot, snapshot_inner_text};
use adamantine_core::session::now_iso8601;

const DONE: &str = "done";
const FAILED: &str = "failed";

/// The `status` of a row that an earlier build stored while it made the summary. One that its
/// process never finished says nothing about the file, so it reads as no row.
const UNFINISHED: &str = "pending";

/// Copies into `fork_id` the file summaries of `source_id` for the file snapshots `fork_id` holds.
pub(crate) fn copy_for_fork(conn: &Connection, source_id: &str, fork_id: &str) -> Result<()> {
    let failed = |source| {
        query_error(format_args!(
            "failed to copy the file summaries of session {source_id}"
        ))(source)
    };
    let mut contents = conn
        .prepare("SELECT content FROM messages WHERE session_id = ?1 AND role = 'system'")
        .map_err(&failed)?;
    let hashes = contents
        .query_map(params![fork_id], |row| row.get::<_, String>(0))
        .map_err(&failed)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(&failed)?
        .into_iter()
        .filter(|content| is_snapshot(content))
        .map(|content| content_hash_hex(snapshot_inner_text(&content).as_bytes()));
    let mut copy = conn
        .prepare(
            "INSERT OR IGNORE INTO file_summaries
             (session_id, content_hash, basename, summary, status, created_at, updated_at)
             SELECT ?1, content_hash, basename, summary, status, created_at, updated_at
             FROM file_summaries
             WHERE session_id = ?2 AND content_hash = ?3",
        )
        .map_err(&failed)?;
    for hash in hashes {
        copy.execute(params![fork_id, source_id, hash])
            .map_err(&failed)?;
    }
    Ok(())
}

impl Database {
    /// The stored summary of the file whose text hashes to `content_hash` in session
    /// `session_id`, or `None` when it has none. Errors when it cannot be read, or its status is
    /// not one a build ever stored.
    pub fn file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
    ) -> Result<Option<FileSummary>> {
        self.conn
            .query_row(
                "SELECT status, summary FROM file_summaries
                 WHERE session_id = ?1 AND content_hash = ?2 AND status != ?3",
                params![session_id, content_hash, UNFINISHED],
                |row| {
                    let status: String = row.get(0)?;
                    let summary = row.get(1)?;
                    match status.as_str() {
                        DONE => Ok(FileSummary::Done(summary)),
                        FAILED => Ok(FileSummary::Failed(summary)),
                        _ => Err(SqlError::FromSqlConversionFailure(
                            0,
                            Type::Text,
                            format!("unknown file_summaries.status: {status}").into(),
                        )),
                    }
                },
            )
            .optional()
            .map_err(query_error("failed to read a file summary"))
    }

    /// Stores `summary` as that of the file named `basename` whose text hashes to `content_hash`
    /// in session `session_id`, in place of the one it has. A failed one never replaces a finished
    /// one, whoever stored that, and nothing is stored in a session deleted meanwhile.
    pub fn store_file_summary(
        &self,
        session_id: &str,
        content_hash: &str,
        basename: &str,
        summary: &FileSummary,
    ) -> Result<()> {
        let (status, text) = match summary {
            FileSummary::Done(summary) => (DONE, summary),
            FileSummary::Failed(reason) => (FAILED, reason),
        };
        let stored = self
            .conn
            .execute(
                "INSERT INTO file_summaries
                 (session_id, content_hash, basename, summary, status, created_at, updated_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?6
                 WHERE EXISTS (SELECT 1 FROM sessions WHERE id = ?1)
                 ON CONFLICT (session_id, content_hash) DO UPDATE
                 SET summary = excluded.summary, status = excluded.status,
                     updated_at = excluded.updated_at
                 WHERE excluded.status = ?7 OR file_summaries.status != ?7",
                params![
                    session_id,
                    content_hash,
                    basename,
                    text,
                    status,
                    now_iso8601(),
                    DONE
                ],
            )
            .map_err(query_error("failed to store a file summary"))?;
        tracing::debug!(
            session_id,
            content_hash,
            status,
            stored,
            "db.file_summaries.store"
        );
        Ok(())
    }

    /// Deletes the rows that earlier builds left for summaries they never finished.
    pub fn delete_unfinished_file_summaries(&self) -> Result<()> {
        let deleted = self
            .conn
            .execute(
                "DELETE FROM file_summaries WHERE status = ?1",
                params![UNFINISHED],
            )
            .map_err(query_error(
                "failed to delete the unfinished file summaries",
            ))?;
        tracing::debug!(deleted, "db.file_summaries.delete_unfinished");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Database {
        let db = Database::in_memory();
        db.execute_batch(
            "INSERT INTO sessions (id, created_at, updated_at)
             VALUES ('s1', 'now', 'now'), ('s2', 'now', 'now')",
        )
        .unwrap();
        db
    }

    fn done(summary: &str) -> FileSummary {
        FileSummary::Done(summary.to_owned())
    }

    fn failed(reason: &str) -> FileSummary {
        FileSummary::Failed(reason.to_owned())
    }

    #[test]
    fn a_new_summary_replaces_the_stored_one_unless_it_failed_and_that_one_is_done() {
        let db = setup();
        for (next, stored) in [
            (failed("first"), failed("first")),
            (failed("second"), failed("second")),
            (done("a summary"), done("a summary")),
            (failed("third"), done("a summary")),
            (done("another"), done("another")),
        ] {
            db.store_file_summary("s1", "hash", "a.md", &next).unwrap();

            assert_eq!(db.file_summary("s1", "hash").unwrap(), Some(stored));
        }
        assert_eq!(db.file_summary("s2", "hash").unwrap(), None);
        assert_eq!(db.file_summary("s1", "other").unwrap(), None);
    }

    #[test]
    fn nothing_is_stored_for_a_deleted_session() {
        let db = setup();
        db.execute_batch("DELETE FROM sessions WHERE id = 's1'")
            .unwrap();

        db.store_file_summary("s1", "hash", "a.md", &done("late"))
            .unwrap();

        assert_eq!(db.file_summary("s1", "hash").unwrap(), None);
    }

    #[test]
    fn a_row_an_earlier_build_never_finished_reads_as_none_and_is_replaced() {
        let db = setup();
        db.execute_batch(
            "INSERT INTO file_summaries
             VALUES ('s1', 'hash', 'a.md', '', 'pending', 'now', 'now')",
        )
        .unwrap();
        assert_eq!(db.file_summary("s1", "hash").unwrap(), None);

        db.store_file_summary("s1", "hash", "a.md", &failed("why"))
            .unwrap();

        assert_eq!(db.file_summary("s1", "hash").unwrap(), Some(failed("why")));
    }

    #[test]
    fn a_status_no_build_stored_is_an_error_that_names_it() {
        let db = setup();
        db.execute_batch(
            "INSERT INTO file_summaries
             VALUES ('s1', 'hash', 'a.md', '', 'unknown', 'now', 'now')",
        )
        .unwrap();

        let error = db.file_summary("s1", "hash").unwrap_err();

        assert!(
            adamantine_core::text::error_chain(&error).contains("unknown file_summaries.status"),
            "{error:?}"
        );
    }
}
