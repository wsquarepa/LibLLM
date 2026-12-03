//! v24 drops `sessions.template`, an instruct preset name that no prompt read: instruct presets are
//! global, not linked from sessions (ADR-0029).

use rusqlite::Connection;

use super::query_error;
use crate::error::Result;

pub(super) const VERSION: i64 = 24;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch("ALTER TABLE sessions DROP COLUMN template;")
        .map_err(query_error(
            "failed to drop the instruct preset name sessions stored",
        ))
}
