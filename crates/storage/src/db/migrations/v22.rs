//! v22 cleans up the instruct, context and reasoning preset tables: it drops the fields that never
//! reached a Turn prompt (ADR-0029), makes the database refuse to delete Raw as it refuses each
//! kind's default, and makes names unique ignoring case (ADR-0018).
//!
//! Until now a name was unique only as spelled, so two presets of a kind can have names that
//! differ only in case. Each table is read in name order, and a name whose folded form an earlier
//! row already has becomes the first " (2)", " (3)" form whose folded form no earlier row and no
//! other row of the table has; each rename is logged.

use std::collections::HashSet;

use adamantine_core::preset::RAW_INSTRUCT_PRESET_ID;
use adamantine_core::text::{first_free_name, folded_name};
use rusqlite::{Connection, params};

use super::query_error;
use crate::error::Result;

pub(super) const VERSION: i64 = 22;

/// The kinds whose table is `<kind>_presets`.
const KINDS: [&str; 3] = ["instruct", "context", "reasoning"];

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE instruct_presets DROP COLUMN wrap;
         ALTER TABLE context_presets DROP COLUMN example_separator;
         ALTER TABLE context_presets DROP COLUMN chat_start;
         ALTER TABLE reasoning_presets DROP COLUMN separator;",
    )
    .map_err(query_error(
        "failed to drop the preset fields that never reached a prompt",
    ))?;
    conn.execute_batch(&format!(
        "CREATE TRIGGER keep_raw_instruct_preset BEFORE DELETE ON instruct_presets
         WHEN OLD.id = '{RAW_INSTRUCT_PRESET_ID}'
         BEGIN
             SELECT RAISE(ABORT, 'the Raw instruct preset cannot be deleted');
         END;",
    ))
    .map_err(query_error("failed to protect the Raw instruct preset"))?;
    for kind in KINDS {
        key_names(conn, kind)?;
    }
    Ok(())
}

/// Stores each `kind` preset's folded name under a unique index, renaming the presets whose names
/// differ only in case from an earlier one.
fn key_names(conn: &Connection, kind: &str) -> Result<()> {
    let rows: Vec<(String, String)> = conn
        .prepare(&format!(
            "SELECT id, name FROM {kind}_presets ORDER BY name"
        ))
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(query_error(&format!(
            "failed to read the {kind} preset names"
        )))?;
    // SQLite adds a NOT NULL column only with a default; every row is given its key below, and
    // every insert writes one.
    conn.execute_batch(&format!(
        "ALTER TABLE {kind}_presets ADD COLUMN name_key TEXT NOT NULL DEFAULT ''"
    ))
    .map_err(query_error(&format!(
        "failed to add the folded name column to the {kind} presets"
    )))?;

    let names: Vec<&str> = rows.iter().map(|(_, name)| name.as_str()).collect();
    for ((id, old_name), name) in rows.iter().zip(distinct_names(&names)) {
        if name != *old_name {
            tracing::warn!(
                kind,
                old_name = %old_name,
                new_name = %name,
                "preset_migration.name_suffixed"
            );
        }
        conn.execute(
            &format!("UPDATE {kind}_presets SET name = ?1, name_key = ?2 WHERE id = ?3"),
            params![name, folded_name(&name), id],
        )
        .map_err(query_error(&format!(
            "failed to store the folded name of {kind} preset {id}"
        )))?;
    }

    conn.execute_batch(&format!(
        "CREATE UNIQUE INDEX idx_{kind}_presets_name_key ON {kind}_presets(name_key)"
    ))
    .map_err(query_error(&format!(
        "failed to index the folded names of the {kind} presets"
    )))
}

/// The name each of `names`, given in name order, is stored under: its own, unless an earlier
/// name has its folded form, in which case the first of `<name> (2)`, `<name> (3)` and so on, the
/// name trimmed, whose folded form no earlier name and none of `names` has.
fn distinct_names(names: &[&str]) -> Vec<String> {
    let existing: HashSet<String> = names.iter().map(|name| folded_name(name)).collect();
    let mut claimed = HashSet::new();
    names
        .iter()
        .map(|&name| {
            let base = name.trim();
            let distinct = first_free_name(
                name.to_owned(),
                |number| format!("{base} ({number})"),
                |candidate| {
                    let key = folded_name(candidate);
                    claimed.contains(&key) || (candidate != name && existing.contains(&key))
                },
            );
            claimed.insert(folded_name(&distinct));
            distinct
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use adamantine_core::preset::{
        DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, OFF_REASONING_PRESET_ID,
    };

    use super::KINDS;
    use crate::db::Database;

    #[test]
    fn a_preset_named_like_another_of_its_kind_in_another_case_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(Database::open(&path, None).unwrap());
        let conn = rusqlite::Connection::open(&path).unwrap();

        for (kind, id) in KINDS.into_iter().zip([
            DEFAULT_INSTRUCT_PRESET_ID,
            DEFAULT_CONTEXT_PRESET_ID,
            OFF_REASONING_PRESET_ID,
        ]) {
            let error = conn
                .execute_batch(&format!(
                    "CREATE TEMP TABLE copy AS SELECT * FROM {kind}_presets WHERE id = '{id}';
                     UPDATE temp.copy SET id = 'twin', name = upper(name);
                     INSERT INTO {kind}_presets SELECT * FROM temp.copy;"
                ))
                .unwrap_err();
            conn.execute_batch("DROP TABLE temp.copy").unwrap();

            assert!(
                error.to_string().contains(&format!(
                    "UNIQUE constraint failed: {kind}_presets.name_key"
                )),
                "{kind}: {error}"
            );
        }
    }
}
