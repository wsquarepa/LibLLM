//! Moves a current database to another schema, for tests that need the database an older or a
//! newer build left behind. Rows of a table a rewinding step rebuilds or drops are lost, not
//! converted back.

use rusqlite::Connection;

use super::CURRENT_VERSION;

/// The oldest schema [`rewind_schema`] reaches: the one 3.1.x shipped.
pub const OLDEST_REWINDABLE_VERSION: i64 = 11;

/// The statements that undo each migration's schema change, newest first.
const UNDO: [(i64, &str); 19] = [
    (
        30,
        "ALTER TABLE sessions ADD COLUMN author_note_at_top INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE characters ADD COLUMN author_note_at_top INTEGER NOT NULL DEFAULT 0;",
    ),
    (
        29,
        "DELETE FROM personas WHERE deleted_at IS NOT NULL;
          DROP INDEX idx_personas_name_key;
          ALTER TABLE personas DROP COLUMN deleted_at;
          CREATE UNIQUE INDEX idx_personas_name_key ON personas(name_key);",
    ),
    (
        28,
        "ALTER TABLE sessions ADD COLUMN character_id TEXT REFERENCES characters(id);
         UPDATE sessions SET character_id = (
             SELECT character_id FROM session_characters WHERE session_id = sessions.id
         )
         WHERE (SELECT COUNT(*) FROM session_characters WHERE session_id = sessions.id) = 1;",
    ),
    (27, ""),
    (
        26,
        "DROP INDEX idx_sampling_presets_name_key;
         ALTER TABLE sampling_presets DROP COLUMN name_key;",
    ),
    (25, "DROP TABLE macros;"),
    (24, "ALTER TABLE sessions ADD COLUMN template TEXT;"),
    (
        23,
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
        22,
        "ALTER TABLE messages DROP COLUMN speaker_id;
         ALTER TABLE messages ADD COLUMN speaker_slug TEXT;
         ALTER TABLE sessions DROP COLUMN character_id;
         ALTER TABLE sessions DROP COLUMN persona_id;
         ALTER TABLE sessions ADD COLUMN character TEXT;
         ALTER TABLE sessions ADD COLUMN persona TEXT;
         DROP TABLE session_characters;
         CREATE TABLE session_characters (
             session_id     TEXT NOT NULL,
             slug           TEXT NOT NULL,
             attach_index   INTEGER NOT NULL,
             talkativeness  REAL NOT NULL DEFAULT 0.5,
             action_points  REAL NOT NULL DEFAULT 0.0,
             PRIMARY KEY (session_id, slug),
             FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
         );
         CREATE INDEX idx_session_characters_session
             ON session_characters(session_id, attach_index);
         DROP TABLE characters;
         CREATE TABLE characters (
             slug TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             description TEXT,
             personality TEXT,
             scenario TEXT,
             first_mes TEXT,
             mes_example TEXT,
             system_prompt TEXT,
             post_history_instructions TEXT,
             alternate_greetings TEXT,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             author_note TEXT,
             author_note_depth INTEGER NOT NULL DEFAULT 4,
             author_note_at_top INTEGER NOT NULL DEFAULT 0,
             creator_notes TEXT,
             picture_key TEXT,
             picture_png BLOB
         );
         DROP TABLE personas;
         CREATE TABLE personas (
             slug TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             persona TEXT NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             picture_key TEXT,
             picture_png BLOB
         );",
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

/// Stamps `conn`, an open (and, when encrypted, keyed) database at [`CURRENT_VERSION`], with the
/// version after it, as a newer build's first migration would.
///
/// # Errors
///
/// When the row cannot be inserted.
pub fn stamp_newer_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO schema_version (version) VALUES (?1)",
        [CURRENT_VERSION + 1],
    )?;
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
