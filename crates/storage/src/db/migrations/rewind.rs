//! Rewinds a current database to an older schema, for tests that need the database an older
//! build left behind. Rows of a table a step rebuilds or drops are lost, not converted back.

use rusqlite::Connection;

use super::CURRENT_VERSION;

/// The oldest schema [`rewind_schema`] reaches: the one 3.1.x shipped.
pub const OLDEST_REWINDABLE_VERSION: i64 = 11;

/// The statements that undo each migration's schema change, newest first.
const UNDO: [(i64, &str); 12] = [
    (23, "ALTER TABLE sessions ADD COLUMN template TEXT;"),
    (
        22,
        "DROP TRIGGER keep_raw_instruct_preset;
         DROP INDEX idx_instruct_presets_name_key;
         ALTER TABLE instruct_presets DROP COLUMN name_key;
         DROP INDEX idx_context_presets_name_key;
         ALTER TABLE context_presets DROP COLUMN name_key;
         DROP INDEX idx_reasoning_presets_name_key;
         ALTER TABLE reasoning_presets DROP COLUMN name_key;
         ALTER TABLE instruct_presets ADD COLUMN wrap INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE context_presets ADD COLUMN example_separator TEXT NOT NULL DEFAULT '';
         ALTER TABLE context_presets ADD COLUMN chat_start TEXT NOT NULL DEFAULT '';
         ALTER TABLE reasoning_presets ADD COLUMN separator TEXT NOT NULL DEFAULT '';",
    ),
    (
        21,
        "DROP TABLE session_worldbooks;
         DROP TABLE worldbooks;
         CREATE TABLE worldbooks (
             slug TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             entries TEXT NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );
         CREATE TABLE session_worldbooks (
             session_id TEXT NOT NULL,
             worldbook_slug TEXT NOT NULL,
             PRIMARY KEY (session_id, worldbook_slug),
             FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
         );",
    ),
    (20, "DROP TABLE regex_rules;"),
    (
        19,
        "DROP INDEX idx_sessions_system_prompt;
         ALTER TABLE sessions DROP COLUMN system_prompt_id;
         ALTER TABLE sessions ADD COLUMN system_prompt TEXT;",
    ),
    (
        18,
        "DROP TABLE system_prompts;
         CREATE TABLE system_prompts (
             slug TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             content TEXT NOT NULL,
             builtin INTEGER NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );",
    ),
    (17, "DROP TRIGGER keep_default_sampling_preset;"),
    (
        16,
        "DROP TABLE instruct_presets;
         DROP TABLE context_presets;
         DROP TABLE reasoning_presets;",
    ),
    (15, "ALTER TABLE personas DROP COLUMN picture_key;"),
    (
        14,
        "DROP INDEX idx_sessions_sampling_preset;
         ALTER TABLE sessions DROP COLUMN sampling_preset_id;
         DROP TABLE sampling_presets;",
    ),
    (
        13,
        "ALTER TABLE characters DROP COLUMN creator_notes;
         ALTER TABLE characters DROP COLUMN picture_key;
         ALTER TABLE characters DROP COLUMN picture_png;
         ALTER TABLE personas DROP COLUMN picture_png;",
    ),
    (12, "ALTER TABLE sessions DROP COLUMN custom_name;"),
];

/// Rewinds `conn`, an open (and, when encrypted, keyed) database at [`CURRENT_VERSION`], to the
/// schema `version` left: every later migration's schema change is undone, newest first, and its
/// `schema_version` row deleted, so the next open migrates it again.
///
/// # Panics
///
/// When `version` is older than [`OLDEST_REWINDABLE_VERSION`] or newer than [`CURRENT_VERSION`].
///
/// # Errors
///
/// When a statement fails, as it does on a database not at [`CURRENT_VERSION`].
pub fn rewind_schema(conn: &Connection, version: i64) -> rusqlite::Result<()> {
    assert!(
        (OLDEST_REWINDABLE_VERSION..=CURRENT_VERSION).contains(&version),
        "schema {version} is outside {OLDEST_REWINDABLE_VERSION}..={CURRENT_VERSION}"
    );
    for (_, statements) in UNDO.iter().filter(|(undone, _)| *undone > version) {
        conn.execute_batch(statements)?;
    }
    conn.execute("DELETE FROM schema_version WHERE version > ?1", [version])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rusqlite::Connection;

    use super::*;
    use crate::db::migrations::run_migrations;
    use crate::db::migrations::tests::run_migrations_through;

    /// Each table's, index's and trigger's name with, for a table, its column names.
    fn shape(conn: &Connection) -> BTreeSet<(String, String, BTreeSet<String>)> {
        let mut statement = conn
            .prepare("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'")
            .unwrap();
        let objects: Vec<(String, String)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        objects
            .into_iter()
            .map(|(kind, name)| {
                let columns = if kind == "table" {
                    let mut info = conn
                        .prepare(&format!("SELECT name FROM pragma_table_info('{name}')"))
                        .unwrap();
                    info.query_map([], |row| row.get(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap()
                } else {
                    BTreeSet::new()
                };
                (kind, name, columns)
            })
            .collect()
    }

    #[test]
    fn every_migration_after_the_oldest_rewindable_schema_has_an_undo_step() {
        let undone: Vec<i64> = UNDO.iter().map(|(version, _)| *version).collect();
        let expected: Vec<i64> = (OLDEST_REWINDABLE_VERSION + 1..=CURRENT_VERSION)
            .rev()
            .collect();
        assert_eq!(undone, expected);
    }

    #[test]
    fn a_rewound_database_has_the_shape_of_one_migrated_to_that_schema_and_migrates_again() {
        for version in OLDEST_REWINDABLE_VERSION..=CURRENT_VERSION {
            let rewound = Connection::open_in_memory().unwrap();
            run_migrations(&rewound).unwrap();
            rewind_schema(&rewound, version).unwrap();
            let built = Connection::open_in_memory().unwrap();
            run_migrations_through(&built, version);

            assert_eq!(shape(&rewound), shape(&built), "schema {version}");
            run_migrations(&rewound).unwrap();
        }
    }
}
