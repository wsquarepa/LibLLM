//! Stores per-template-hash dismissals so the server template banner does not ask again about a
//! template the user already dismissed.

use rusqlite::params;

use super::Database;
use crate::error::{DbError, Result};
use adamantine_core::timed_result;

impl Database {
    pub fn is_template_dismissed(&self, template_hash: &str) -> Result<bool> {
        timed_result!(tracing::Level::DEBUG, "db.dismissed_template.lookup", hash = template_hash ; {
            let exists: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM dismissed_template_prompts WHERE template_hash = ?1)",
                    params![template_hash],
                    |row| row.get(0),
                )
                .map_err(|source| DbError::Query {
                    context: "failed to query dismissed_template_prompts".to_owned(),
                    source,
                })?;
            Ok(exists)
        })
    }

    pub fn record_template_dismissal(&self, template_hash: &str) -> Result<()> {
        timed_result!(tracing::Level::INFO, "db.dismissed_template.record", hash = template_hash ; {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| DbError::SystemTimeBeforeEpoch)?
                .as_secs() as i64;
            self.conn
                .execute(
                    "INSERT INTO dismissed_template_prompts (template_hash, dismissed_at) \
                     VALUES (?1, ?2) \
                     ON CONFLICT(template_hash) DO UPDATE SET dismissed_at = excluded.dismissed_at",
                    params![template_hash, now],
                )
                .map_err(|source| DbError::Query {
                    context: "failed to record template dismissal".to_owned(),
                    source,
                })?;
            Ok(())
        })
    }

    pub fn clear_dismissed_templates(&self) -> Result<u64> {
        timed_result!(tracing::Level::INFO, "db.dismissed_template.clear_all", ; {
            let affected = self
                .conn
                .execute("DELETE FROM dismissed_template_prompts", [])
                .map_err(|source| DbError::Query {
                    context: "failed to clear dismissed_template_prompts".to_owned(),
                    source,
                })?;
            Ok(affected as u64)
        })
    }

    /// How many server templates are dismissed.
    pub fn count_dismissed_templates(&self) -> Result<u64> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM dismissed_template_prompts",
                [],
                |row| row.get(0),
            )
            .map_err(|source| DbError::Query {
                context: "failed to count dismissed_template_prompts".to_owned(),
                source,
            })?;
        Ok(count.unsigned_abs())
    }
}

#[cfg(test)]
mod tests {
    use crate::db::Database;

    #[test]
    fn unknown_hash_is_not_dismissed() {
        let db = Database::in_memory();
        assert!(!db.is_template_dismissed("deadbeef").unwrap());
    }

    #[test]
    fn record_is_idempotent() {
        let db = Database::in_memory();
        db.record_template_dismissal("abc123").unwrap();
        db.record_template_dismissal("abc123").unwrap();
        assert!(db.is_template_dismissed("abc123").unwrap());
        let count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM dismissed_template_prompts",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn clear_all_removes_entries_and_returns_count() {
        let db = Database::in_memory();
        db.record_template_dismissal("h1").unwrap();
        db.record_template_dismissal("h2").unwrap();
        db.record_template_dismissal("h3").unwrap();
        let removed = db.clear_dismissed_templates().unwrap();
        assert_eq!(removed, 3);
        assert!(!db.is_template_dismissed("h1").unwrap());
    }

    #[test]
    fn count_follows_records_and_clearing() {
        let db = Database::in_memory();
        assert_eq!(db.count_dismissed_templates().unwrap(), 0);
        db.record_template_dismissal("h1").unwrap();
        db.record_template_dismissal("h2").unwrap();
        db.record_template_dismissal("h2").unwrap();
        assert_eq!(db.count_dismissed_templates().unwrap(), 2);
        db.clear_dismissed_templates().unwrap();
        assert_eq!(db.count_dismissed_templates().unwrap(), 0);
    }

    #[test]
    fn clear_all_on_empty_returns_zero() {
        let db = Database::in_memory();
        let removed = db.clear_dismissed_templates().unwrap();
        assert_eq!(removed, 0);
    }
}
