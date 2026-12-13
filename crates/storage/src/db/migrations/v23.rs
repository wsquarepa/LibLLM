//! v23 cleans up the instruct, context and reasoning preset tables: it drops the fields that never
//! reached a Turn prompt (ADR-0029), makes the database refuse to delete Raw as it refuses each
//! kind's default, and makes names unique ignoring case (ADR-0018).
//!
//! Until now a name was unique only as spelled and stored as the 3.x file stem gave it, so two
//! presets of a kind can have names that differ only in case, and a name can have surrounding
//! whitespace or be blank. Every name is trimmed, and a blank one becomes "Unnamed". The built-ins
//! keep their names. Then every other preset, in name order, whose folded name a built-in or an
//! earlier preset already has becomes the first " (2)", " (3)" form whose folded form no built-in,
//! no earlier preset and no other preset's name has; of presets whose names trim to the same
//! name, one already stored that way comes first and keeps it. Each changed name is logged.

use std::collections::HashSet;

use adamantine_core::preset::{
    RAW_INSTRUCT_PRESET_ID, Stored, builtin_context_presets, builtin_instruct_presets,
    builtin_reasoning_presets,
};
use adamantine_core::text::{first_free_name, folded_name};
use rusqlite::{Connection, params};

use crate::error::{Result, query_error};

pub(super) const VERSION: i64 = 23;

/// What a name that is blank once trimmed becomes.
const BLANK_NAME: &str = "Unnamed";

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
    key_names(conn, "instruct", &ids(builtin_instruct_presets()))?;
    key_names(conn, "context", &ids(builtin_context_presets()))?;
    key_names(conn, "reasoning", &ids(builtin_reasoning_presets()))
}

fn ids<T>(built_ins: Vec<Stored<T>>) -> HashSet<String> {
    built_ins.iter().map(|row| row.id.to_string()).collect()
}

/// Stores each `kind` preset's folded name under a unique index, after making the names distinct
/// as the module describes. `built_ins` holds the UUIDs of the kind's built-ins.
fn key_names(conn: &Connection, kind: &str, built_ins: &HashSet<String>) -> Result<()> {
    let rows: Vec<(String, String)> = conn
        .prepare(&format!(
            "SELECT id, name FROM {kind}_presets ORDER BY name, id"
        ))
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(query_error(format_args!(
            "failed to read the {kind} preset names"
        )))?;
    // SQLite adds a NOT NULL column only with a default; every row is given its key below, and
    // every insert writes one.
    conn.execute_batch(&format!(
        "ALTER TABLE {kind}_presets ADD COLUMN name_key TEXT NOT NULL DEFAULT ''"
    ))
    .map_err(query_error(format_args!(
        "failed to add the folded name column to the {kind} presets"
    )))?;

    let names: Vec<(&str, bool)> = rows
        .iter()
        .map(|(id, name)| (name.as_str(), built_ins.contains(id)))
        .collect();
    for ((id, old_name), name) in rows.iter().zip(distinct_names(&names)) {
        if name != *old_name {
            tracing::warn!(
                kind,
                old_name = %old_name,
                new_name = %name,
                "preset_migration.renamed"
            );
        }
        conn.execute(
            &format!("UPDATE {kind}_presets SET name = ?1, name_key = ?2 WHERE id = ?3"),
            params![name, folded_name(&name), id],
        )
        .map_err(query_error(format_args!(
            "failed to store the folded name of {kind} preset {id}"
        )))?;
    }

    conn.execute_batch(&format!(
        "CREATE UNIQUE INDEX idx_{kind}_presets_name_key ON {kind}_presets(name_key)"
    ))
    .map_err(query_error(format_args!(
        "failed to index the folded names of the {kind} presets"
    )))
}

/// `name` trimmed, or [`BLANK_NAME`] when that leaves nothing.
fn base_name(name: &str) -> &str {
    match name.trim() {
        "" => BLANK_NAME,
        trimmed => trimmed,
    }
}

/// The name each of `rows`, given in name order with whether it is a built-in, is stored under, as
/// the module describes.
pub(super) fn distinct_names(rows: &[(&str, bool)]) -> Vec<String> {
    let existing: HashSet<String> = rows
        .iter()
        .map(|&(name, _)| folded_name(base_name(name)))
        .collect();
    let mut claimed: HashSet<String> = rows
        .iter()
        .filter(|&&(_, built_in)| built_in)
        .map(|&(name, _)| folded_name(base_name(name)))
        .collect();
    let mut names: Vec<String> = rows
        .iter()
        .map(|&(name, _)| base_name(name).to_owned())
        .collect();
    let mut others: Vec<usize> = (0..rows.len()).filter(|&row| !rows[row].1).collect();
    // Of the rows whose names trim to the same base, one stored as the base already keeps it;
    // the sort is stable, so the rest keep their stored order.
    others.sort_by_key(|&row| {
        let stored = rows[row].0;
        (base_name(stored), stored != base_name(stored))
    });
    for row in others {
        let base = base_name(rows[row].0);
        let name = first_free_name(
            base.to_owned(),
            |number| format!("{base} ({number})"),
            |candidate| {
                let key = folded_name(candidate);
                claimed.contains(&key) || (candidate != base && existing.contains(&key))
            },
        );
        claimed.insert(folded_name(&name));
        names[row] = name;
    }
    names
}

#[cfg(test)]
mod tests {
    use adamantine_core::preset::{
        DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, OFF_REASONING_PRESET_ID,
        RAW_INSTRUCT_PRESET_ID,
    };

    use super::distinct_names;
    use crate::db::Database;

    #[test]
    fn a_name_already_stored_trimmed_keeps_it_over_a_padded_or_blank_one() {
        let names = distinct_names(&[
            ("", false),
            (" Mine ", false),
            ("Mine", false),
            ("Unnamed", false),
        ]);

        assert_eq!(names, ["Unnamed (2)", "Mine (2)", "Mine", "Unnamed"]);
    }

    #[test]
    fn a_built_in_keeps_its_name_and_a_suffix_skips_every_name_in_use() {
        let names = distinct_names(&[("ChatML", true), ("chatml", false), ("ChatML (2)", false)]);

        assert_eq!(names, ["ChatML", "chatml (3)", "ChatML (2)"]);
    }

    #[test]
    fn the_database_refuses_to_delete_raw() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(Database::open(&path, None).unwrap());
        let conn = rusqlite::Connection::open(&path).unwrap();

        let error = conn
            .execute(
                "DELETE FROM instruct_presets WHERE id = ?1",
                [RAW_INSTRUCT_PRESET_ID.to_string()],
            )
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("the Raw instruct preset cannot be deleted"),
            "{error}"
        );
    }

    #[test]
    fn a_preset_named_like_another_of_its_kind_in_another_case_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(Database::open(&path, None).unwrap());
        let conn = rusqlite::Connection::open(&path).unwrap();

        for (kind, id) in [
            ("instruct", DEFAULT_INSTRUCT_PRESET_ID),
            ("context", DEFAULT_CONTEXT_PRESET_ID),
            ("reasoning", OFF_REASONING_PRESET_ID),
        ] {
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
