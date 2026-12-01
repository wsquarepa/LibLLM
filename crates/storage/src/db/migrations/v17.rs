//! v17 protects the default sampling preset from deletion at the database layer.

use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use rusqlite::Connection;

use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 17;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "CREATE TRIGGER keep_default_sampling_preset BEFORE DELETE ON sampling_presets
         WHEN OLD.id = '{DEFAULT_SAMPLING_PRESET_ID}'
         BEGIN
             SELECT RAISE(ABORT, 'the default sampling preset cannot be deleted');
         END;",
    ))
    .map_err(|source| DbError::Query {
        context: "failed to protect the default sampling preset".into(),
        source,
    })
}
