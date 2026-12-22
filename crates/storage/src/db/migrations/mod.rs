//! Versioned database migration runner.
//!
//! A migration that is only a batch of SQL statements is a constant in `sql_steps.rs`; any other
//! lives in its own file (`v6.rs`, `v7.rs`, ...) and exposes a migration function. `run_migrations`
//! reads the current schema version, runs every missing step in order, and
//! stamps each one as it finishes. A new migration is its constant, or its file and
//! `mod vN;` declaration, with an entry in the `MIGRATIONS` table below and a bump of
//! `CURRENT_VERSION`.

#[cfg(any(test, feature = "test-support"))]
pub mod rewind;
mod sql_steps;
mod v11;
mod v12;
mod v14;
mod v15;
mod v16;
mod v17;
mod v18;
mod v19;
mod v20;
mod v21;
mod v22;
mod v23;
mod v25;
mod v26;
mod v27;
mod v6;
mod v7;
mod v9;

use std::collections::{HashMap, HashSet};

use adamantine_core::identity::migrated_id;
use adamantine_core::preset::PresetFiles;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::{error_chain, first_free_name, folded_name};
use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::error::{Result, query_error};

pub use v25::{LegacyMacro, legacy_macros};

pub const CURRENT_VERSION: i64 = 30;

/// The migrations SQLite only allows with foreign keys off (see [`without_foreign_keys`]): adding
/// a column referencing another table with a non-NULL default, and rebuilding a table that
/// another references.
const FOREIGN_KEYS_OFF_IN: [i64; 3] = [v14::VERSION, v19::VERSION, v26::VERSION];

/// The migration that creates the sampling preset table.
pub const SAMPLING_PRESET_VERSION: i64 = v14::VERSION;

/// The migration that imports the preset files: [`MigrationInputs::preset_files`] only reaches a
/// database whose schema is older than this.
pub const PRESET_IMPORT_VERSION: i64 = v16::VERSION;

/// The migration that creates the macro table and imports [`MigrationInputs::macros`] into it.
pub const MACRO_IMPORT_VERSION: i64 = v25::VERSION;

/// A table of the user's content, with the migration that created it and the name the user knows
/// its rows by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentTable {
    /// The schema version whose migration created the table.
    pub added_in: i64,
    pub table: &'static str,
    /// Plural, lowercase, as it reads inside a sentence: "sampling presets".
    pub label: &'static str,
}

/// Every content table a backup can predate. Restoring such a backup discards the table's rows,
/// so the migration that creates a content table adds its row here.
///
/// The restore guard counts a live row as the user's when no row of a freshly created database
/// equals it, column for column. A migration that seeds rows into a content table must therefore
/// seed them identically every time, with fixed ids and timestamps and no random or clock-derived
/// values: a seeded row that differs between two databases is counted as the user's, and the
/// guard refuses a restore that would discard nothing.
pub const CONTENT_TABLES: &[ContentTable] = &[
    ContentTable {
        added_in: SAMPLING_PRESET_VERSION,
        table: "sampling_presets",
        label: "sampling presets",
    },
    ContentTable {
        added_in: PRESET_IMPORT_VERSION,
        table: "instruct_presets",
        label: "instruct presets",
    },
    ContentTable {
        added_in: PRESET_IMPORT_VERSION,
        table: "context_presets",
        label: "context presets",
    },
    ContentTable {
        added_in: PRESET_IMPORT_VERSION,
        table: "reasoning_presets",
        label: "reasoning presets",
    },
    ContentTable {
        added_in: v20::VERSION,
        table: "regex_rules",
        label: "regex rules",
    },
    ContentTable {
        added_in: MACRO_IMPORT_VERSION,
        table: "macros",
        label: "macros",
    },
];

/// What the migrations take from outside the database. Every migration is handed all of it.
#[derive(Debug, Default, Clone)]
pub struct MigrationInputs {
    /// Seeds the Default sampling preset.
    pub sampling: SamplingParams,
    /// The user's preset files, imported into the preset tables.
    pub preset_files: PresetFiles,
    /// The `[[regex]]` entries of `config.toml`, in order, imported into the regex rule table.
    pub regex_rules: Vec<RegexRule>,
    /// The 3.x `[macros]` table of `config.toml`, name to template, imported into the macro
    /// table.
    pub macros: HashMap<String, String>,
}

type Migration = fn(&Connection, &MigrationInputs) -> Result<()>;

/// What a migration does.
enum Step {
    /// One batch of SQL statements, whose failure is reported as `context`.
    Sql {
        sql: &'static str,
        context: &'static str,
    },
    Code(Migration),
}

const fn sql(sql: &'static str, context: &'static str) -> Step {
    Step::Sql { sql, context }
}

const MIGRATIONS: &[(i64, Step)] = &[
    (1, sql(sql_steps::V1, "failed to run migration v1")),
    (2, sql(sql_steps::V2, "failed to run migration v2")),
    (3, sql(sql_steps::V3, "failed to run migration v3")),
    (
        4,
        sql(
            sql_steps::V4,
            "failed to create dismissed_template_prompts table",
        ),
    ),
    (5, sql(sql_steps::V5, "failed to run migration v5")),
    (6, Step::Code(|conn, _| v6::migrate(conn))),
    (7, Step::Code(|conn, _| v7::migrate(conn))),
    (8, sql(sql_steps::V8, "failed to run migration v8")),
    (9, Step::Code(|conn, _| v9::migrate(conn))),
    (
        10,
        sql(
            sql_steps::V10,
            "failed to rebuild dismissed_template_prompts with NOT NULL constraint",
        ),
    ),
    (11, Step::Code(|conn, _| v11::migrate(conn))),
    (12, Step::Code(|conn, _| v12::migrate(conn))),
    (
        13,
        sql(
            sql_steps::V13,
            "failed to add character and persona picture columns and character creator notes",
        ),
    ),
    (v14::VERSION, Step::Code(v14::migrate)),
    (v15::VERSION, Step::Code(|conn, _| v15::migrate(conn))),
    (v16::VERSION, Step::Code(v16::migrate)),
    (v17::VERSION, Step::Code(|conn, _| v17::migrate(conn))),
    (v18::VERSION, Step::Code(|conn, _| v18::migrate(conn))),
    (v19::VERSION, Step::Code(|conn, _| v19::migrate(conn))),
    (v20::VERSION, Step::Code(v20::migrate)),
    (v21::VERSION, Step::Code(|conn, _| v21::migrate(conn))),
    (v22::VERSION, Step::Code(|conn, _| v22::migrate(conn))),
    (v23::VERSION, Step::Code(|conn, _| v23::migrate(conn))),
    (
        24,
        sql(
            sql_steps::V24,
            "failed to drop the instruct preset name sessions stored",
        ),
    ),
    (v25::VERSION, Step::Code(v25::migrate)),
    (v26::VERSION, Step::Code(|conn, _| v26::migrate(conn))),
    (v27::VERSION, Step::Code(|conn, _| v27::migrate(conn))),
    (
        28,
        sql(
            sql_steps::V28,
            "failed to move the sessions' characters into their casts",
        ),
    ),
    (
        29,
        sql(sql_steps::V29, "failed to preserve deleted personas"),
    ),
    (
        30,
        sql(
            sql_steps::V30,
            "failed to store pinned author's notes at depth 0",
        ),
    ),
];

/// Runs the one step stamped `version`, without the runner around it.
#[cfg(test)]
fn run_step(conn: &Connection, version: i64) -> Result<()> {
    let (_, step) = MIGRATIONS
        .iter()
        .find(|(target, _)| *target == version)
        .expect("a migration is stamped with this version");
    step.run(version, conn, &MigrationInputs::default())
}

impl Step {
    fn run(&self, version: i64, conn: &Connection, inputs: &MigrationInputs) -> Result<()> {
        match self {
            Self::Sql { sql, context } => {
                let phase = format!("v{version}");
                adamantine_core::timed_result!(tracing::Level::INFO, "db.migrate", phase = phase.as_str() ; {
                    conn.execute_batch(sql).map_err(query_error(context))
                })
            }
            Self::Code(migrate) => migrate(conn, inputs),
        }
    }
}

pub fn run_migrations(conn: &Connection) -> Result<()> {
    run_migrations_with_inputs(conn, &MigrationInputs::default())
}

pub(super) fn run_migrations_with_inputs(
    conn: &Connection,
    inputs: &MigrationInputs,
) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.migrate", ; {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (
                version INTEGER NOT NULL
            );",
        )
        .map_err(query_error("failed to create schema_version table"))?;

        let version: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_version",
                [],
                |row| row.get(0),
            )
            .map_err(query_error("failed to read schema version"))?;

        let mut applied = 0usize;
        for (target, step) in MIGRATIONS {
            let target = *target;
            if version < target {
                let apply = || apply_migration(conn, target, |conn| step.run(target, conn, inputs));
                if FOREIGN_KEYS_OFF_IN.contains(&target) {
                    without_foreign_keys(conn, apply)?;
                } else {
                    apply()?;
                }
                applied += 1;
            }
        }

        tracing::info!(
            phase = "summary",
            from_version = version,
            to_version = CURRENT_VERSION,
            applied = applied,
            "db.migrate",
        );
        Ok(())
    })
}

/// The schema version stamped in `conn`, 0 for a database no migration has run on. Reads only.
pub fn schema_version(conn: &Connection) -> Result<i64> {
    schema_version_in(conn, "main")
}

/// Reads the application schema version of the named SQLite schema, or zero when unstamped.
pub fn schema_version_in(conn: &Connection, schema: &str) -> Result<i64> {
    let quoted_schema = schema.replace('"', "\"\"");
    let has_table: bool = conn
        .query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM \"{quoted_schema}\".sqlite_master WHERE type = 'table' AND name = 'schema_version')"),
            [],
            |row| row.get(0),
        )
        .map_err(query_error("failed to look for the schema_version table"))?;
    if !has_table {
        return Ok(0);
    }
    conn.query_row(
        &format!("SELECT COALESCE(MAX(version), 0) FROM \"{quoted_schema}\".schema_version"),
        [],
        |row| row.get(0),
    )
    .map_err(query_error("failed to read schema version"))
}

fn stamp_version(conn: &Connection, version: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO schema_version (version) VALUES (?1)",
        rusqlite::params![version],
    )
    .map_err(query_error("failed to record schema version"))?;
    Ok(())
}

/// Runs one migration and records its version in a single transaction so a crash
/// mid-upgrade rolls back instead of leaving a half-applied schema.
fn apply_migration(
    conn: &Connection,
    version: i64,
    migrate: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(query_error("failed to begin migration transaction"))?;
    migrate(conn)?;
    stamp_version(conn, version)?;
    tx.commit()
        .map_err(query_error("failed to commit migration transaction"))?;
    Ok(())
}

/// SQLite refuses the schema changes of [`FOREIGN_KEYS_OFF_IN`] while foreign keys are enforced,
/// and it ignores the pragma inside a transaction, so enforcement is switched off around the
/// whole migration.
fn without_foreign_keys(conn: &Connection, migrate: impl FnOnce() -> Result<()>) -> Result<()> {
    let enabled: bool = conn
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .map_err(query_error(
            "failed to read the foreign key setting before a migration",
        ))?;
    set_foreign_keys(conn, false)?;
    let migrated = migrate();
    after_restore(migrated, set_foreign_keys(conn, enabled))
}

fn set_foreign_keys(conn: &Connection, enabled: bool) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", enabled)
        .map_err(query_error(format_args!(
            "failed to set foreign key enforcement to {enabled} for a migration"
        )))
}

/// The outcome of a migration followed by restoring a connection setting. The migration's error
/// is the cause worth reporting, so a restore error that comes with it is only logged.
fn after_restore(migrated: Result<()>, restored: Result<()>) -> Result<()> {
    match (migrated, restored) {
        (Err(error), Err(restore_error)) => {
            tracing::error!(error = %error_chain(&restore_error), "db.migrate.foreign_keys_not_restored");
            Err(error)
        }
        (migrated, restored) => migrated.and(restored),
    }
}

/// The name each of `rows`, given as (name, old slug) in row order, is stored under: its name
/// trimmed, or its old slug trimmed when that leaves nothing, with the first " (2)", " (3)" suffix
/// whose folded form no earlier row has when its own folded form is taken. Returns the names and
/// how many were suffixed.
fn distinct_names<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>) -> (Vec<String>, usize) {
    let mut taken = HashSet::new();
    let mut renamed = 0;
    let names = rows
        .into_iter()
        .map(|(name, slug)| {
            let base = match name.trim() {
                "" => slug.trim(),
                trimmed => trimmed,
            };
            let name = first_free_name(
                base.to_owned(),
                |number| format!("{base} ({number})"),
                |name| taken.contains(&folded_name(name)),
            );
            taken.insert(folded_name(&name));
            if name != base {
                renamed += 1;
            }
            name
        })
        .collect();
    (names, renamed)
}

/// Every row of `sql`, each read by `read`. A failure is reported as `what` and the query.
fn read_rows<T>(
    conn: &Connection,
    what: &str,
    sql: &str,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let query = || {
        conn.prepare(sql)?
            .query_map([], read)?
            .collect::<rusqlite::Result<_>>()
    };
    query().map_err(query_error(format_args!("{what}: {sql}")))
}

#[cfg(test)]
mod tests {
    use adamantine_core::character::{CHARACTER_KIND, CharacterId};
    use adamantine_core::identity::migrated_id;
    use adamantine_core::text::error_chain;
    use rusqlite::Connection;

    use super::run_migrations;
    use super::{CURRENT_VERSION, MIGRATIONS, MigrationInputs};
    use crate::error::query_error;

    #[test]
    fn migration_table_is_strictly_ascending_and_ends_at_current_version() {
        let versions: Vec<i64> = MIGRATIONS.iter().map(|(version, _)| *version).collect();
        assert!(
            versions.windows(2).all(|pair| pair[0] < pair[1]),
            "migration versions must be strictly ascending: {versions:?}"
        );
        assert_eq!(versions.last().copied(), Some(CURRENT_VERSION));
    }

    #[test]
    fn a_failed_migration_is_reported_over_a_failed_foreign_key_restore() {
        let failed = |context: &str| Err(query_error(context)(rusqlite::Error::InvalidQuery));
        let reported = |migrated, restored| {
            super::after_restore(migrated, restored)
                .err()
                .map(|error| error_chain(&error))
        };

        let migration = Some("migration: Query is not read-only".to_owned());
        let restore = Some("restore: Query is not read-only".to_owned());
        assert_eq!(reported(failed("migration"), failed("restore")), migration);
        assert_eq!(reported(failed("migration"), Ok(())), migration);
        assert_eq!(reported(Ok(()), failed("restore")), restore);
        assert_eq!(reported(Ok(()), Ok(())), None);
    }

    #[test]
    fn migrations_are_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();

        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::CURRENT_VERSION);
    }

    #[test]
    fn upgrade_from_v1_preserves_existing_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (1);",
        )
        .unwrap();
        super::run_step(&conn, 1).unwrap();
        conn.execute(
            "INSERT INTO characters (slug, name, created_at, updated_at)
             VALUES ('alice', 'Alice', '2026-01-01', '2026-01-01')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let name: String = conn
            .query_row("SELECT name FROM characters", [], |row| row.get(0))
            .unwrap();
        assert_eq!(name, "Alice");
    }

    #[test]
    fn upgrade_from_v2_preserves_existing_messages() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (2);",
        )
        .unwrap();
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp)
             VALUES (0, 's1', NULL, NULL, 'assistant', 'hello', 'now')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let content: String = conn
            .query_row(
                "SELECT content FROM messages WHERE session_id = 's1' AND id = 0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let thought_seconds: Option<i64> = conn
            .query_row(
                "SELECT thought_seconds FROM messages WHERE session_id = 's1' AND id = 0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(content, "hello");
        assert_eq!(thought_seconds, None);
    }

    #[test]
    fn cascade_deletes_file_summaries_when_session_deleted() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();

        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO file_summaries (session_id, content_hash, basename, summary, status, created_at, updated_at)
             VALUES ('s1', 'hash1', 'a.md', 'summary', 'done', 'now', 'now')",
            [],
        )
        .unwrap();

        conn.execute("DELETE FROM sessions WHERE id='s1'", [])
            .unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM file_summaries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn upgrade_from_v4_preserves_existing_sessions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (4);",
        )
        .unwrap();
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, character, created_at, updated_at)
             VALUES ('s-pre-v6', 'Aria', 'now', 'now')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let character: Option<String> = conn
            .query_row(
                "SELECT c.name FROM session_characters m JOIN characters c ON c.id = m.character_id
                 WHERE m.session_id = 's-pre-v6'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let note: Option<String> = conn
            .query_row(
                "SELECT author_note FROM sessions WHERE id = 's-pre-v6'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let depth: i64 = conn
            .query_row(
                "SELECT author_note_depth FROM sessions WHERE id = 's-pre-v6'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(character.as_deref(), Some("Aria"));
        assert_eq!(note, None);
        assert_eq!(depth, 4);
    }

    #[test]
    fn v7_triggers_keep_fts_in_sync() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp)
             VALUES (0, 's1', NULL, NULL, 'user', 'hello redact world', 'now')",
            [],
        )
        .unwrap();

        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'redact'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "INSERT trigger did not populate FTS");

        conn.execute(
            "UPDATE messages SET content = 'hello world' WHERE session_id = 's1' AND id = 0",
            [],
        )
        .unwrap();
        let hits_after_update: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'redact'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits_after_update, 0, "UPDATE trigger did not retokenize");

        conn.execute(
            "DELETE FROM messages WHERE session_id = 's1' AND id = 0",
            [],
        )
        .unwrap();
        let hits_after_delete: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'world'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits_after_delete, 0, "DELETE trigger did not purge FTS row");
    }

    #[test]
    fn v7_backfill_indexes_pre_existing_messages() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (4);",
        )
        .unwrap();
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp)
             VALUES (0, 's1', NULL, NULL, 'user', 'pre-existing redact text', 'now')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'redact'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "backfill did not index existing messages");
    }

    #[test]
    fn upgrade_from_v4_backfills_solo_session_characters() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (4);",
        )
        .unwrap();
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();

        conn.execute(
            "INSERT INTO sessions (id, character, created_at, updated_at)
             VALUES ('s-solo', 'alice', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, character, created_at, updated_at)
             VALUES ('s-bare', NULL, 'now', 'now')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let solo_attachments: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_characters WHERE session_id = 's-solo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(solo_attachments, 1);

        let (slug, idx, talk, ap): (String, i64, f64, f64) = conn
            .query_row(
                "SELECT c.name, m.attach_index, m.talkativeness, m.action_points
                 FROM session_characters m JOIN characters c ON c.id = m.character_id
                 WHERE m.session_id = 's-solo'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(slug, "alice");
        assert_eq!(idx, 0);
        assert!((talk - 1.0).abs() < 1e-6);
        assert!((ap - 0.0).abs() < 1e-6);

        let bare_attachments: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_characters WHERE session_id = 's-bare'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(bare_attachments, 0);
    }

    #[test]
    fn cascade_deletes_session_characters_when_session_deleted() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();

        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
            [],
        )
        .unwrap();
        crate::db::test_rows::store_characters(&conn, &["alice"]);
        conn.execute(
            "INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness, action_points)
             VALUES ('s1', ?1, 0, 1.0, 0.0)",
            [crate::db::test_rows::character("alice").to_string()],
        ).unwrap();

        conn.execute("DELETE FROM sessions WHERE id='s1'", [])
            .unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_characters", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn v6_migration_is_idempotent_when_author_note_columns_already_exist() {
        // Simulate a database from the old intermediate build where author_note
        // columns were added as schema version 5. Run v6 again; it must succeed.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        // Run v1-v5 to get the full base schema including session_characters,
        // which v8 requires when it later runs UPDATE session_characters.
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        super::run_step(&conn, 5).unwrap();
        // Stamp versions 1-5 as if the old intermediate build ran v5=author_note.
        for v in 1..=5i64 {
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![v],
            )
            .unwrap();
        }
        // Add the author_note columns manually (as the old build did under v5).
        conn.execute_batch(
            "ALTER TABLE sessions ADD COLUMN author_note TEXT;
             ALTER TABLE sessions ADD COLUMN author_note_depth INTEGER NOT NULL DEFAULT 4;
             ALTER TABLE sessions ADD COLUMN author_note_at_top INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE characters ADD COLUMN author_note TEXT;
             ALTER TABLE characters ADD COLUMN author_note_depth INTEGER NOT NULL DEFAULT 4;
             ALTER TABLE characters ADD COLUMN author_note_at_top INTEGER NOT NULL DEFAULT 0;",
        )
        .unwrap();

        // run_migrations must succeed even though v6 columns already exist.
        run_migrations(&conn).unwrap();

        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::CURRENT_VERSION);

        // Columns must still be present.
        let mut stmt = conn.prepare("PRAGMA table_info(sessions)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in ["author_note", "author_note_depth"] {
            assert!(
                cols.iter().any(|c| c == expected),
                "column '{expected}' missing after idempotent v6; got {cols:?}"
            );
        }
    }

    fn assert_author_note_columns(conn: &Connection, table: &str) {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for expected in ["author_note", "author_note_depth"] {
            assert!(
                cols.iter().any(|c| c == expected),
                "missing column '{expected}' on {table}; got {cols:?}"
            );
        }
    }

    #[test]
    fn v6_heals_partial_author_note_columns_from_v5() {
        // Intermediate build stamped at v5 added only `author_note` (not depth /
        // at_top). Upgrading through v6 must add the missing columns independently.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        super::run_step(&conn, 5).unwrap();
        for v in 1..=5i64 {
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![v],
            )
            .unwrap();
        }
        conn.execute_batch(
            "ALTER TABLE sessions ADD COLUMN author_note TEXT;
             ALTER TABLE characters ADD COLUMN author_note TEXT;",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::CURRENT_VERSION);
        assert_author_note_columns(&conn, "sessions");
        assert_author_note_columns(&conn, "characters");

        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s-partial', 'now', 'now')",
            [],
        )
        .unwrap();
        let depth: i64 = conn
            .query_row(
                "SELECT author_note_depth FROM sessions WHERE id = 's-partial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(depth, 4);
    }

    #[test]
    fn v11_heals_partial_author_note_columns_already_stamped_past_v6() {
        // Buggy v6 only checked for `author_note` and skipped depth/at_top when
        // it was already present. DBs stamped >= 6 never re-ran v6, so v11 heals.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        super::run_step(&conn, 5).unwrap();
        // Stamp through v10 without the real v6 body: only author_note landed.
        for v in 1..=10i64 {
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![v],
            )
            .unwrap();
        }
        conn.execute_batch(
            "ALTER TABLE sessions ADD COLUMN author_note TEXT;
             ALTER TABLE characters ADD COLUMN author_note TEXT;",
        )
        .unwrap();

        // Only author_note is present before v11.
        let mut stmt = conn.prepare("PRAGMA table_info(sessions)").unwrap();
        let cols_before: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(cols_before.iter().any(|c| c == "author_note"));
        assert!(!cols_before.iter().any(|c| c == "author_note_depth"));
        assert!(!cols_before.iter().any(|c| c == "author_note_at_top"));

        run_migrations(&conn).unwrap();

        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::CURRENT_VERSION);
        assert_author_note_columns(&conn, "sessions");
        assert_author_note_columns(&conn, "characters");
    }

    #[test]
    fn v12_adds_a_null_custom_name_and_leaves_existing_sessions_listing_unchanged() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 11);
        conn.execute(
            "INSERT INTO sessions (id, display_name, character, created_at, updated_at)
             VALUES ('old', 'aria', 'aria', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let custom: Option<String> = conn
            .query_row(
                "SELECT custom_name FROM sessions WHERE id = 'old'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(custom, None);
        let listed = super::super::Database::from_connection(conn)
            .list_sessions()
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "aria");
        assert_eq!(
            listed[0].characters,
            [CharacterId::from_uuid(migrated_id(CHARACTER_KIND, "aria"))]
        );
    }

    #[test]
    fn v15_keys_stored_persona_pictures_and_keeps_the_key_ahead_of_the_bytes() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 14);
        conn.execute_batch(
            "INSERT INTO personas (slug, name, persona, created_at, updated_at, picture_png)
             VALUES ('ada', 'Ada', 'curious', 'now', 'now', x'89504e47'),
                    ('bob', 'Bob', 'wise', 'now', 'now', NULL);",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let stored = |name: &str| -> (Option<String>, Option<Vec<u8>>, String) {
            conn.query_row(
                "SELECT picture_key, picture_png, persona FROM personas WHERE name = ?1",
                [name],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
        };
        let png = vec![0x89, 0x50, 0x4e, 0x47];
        let key = blake3::hash(&png).to_hex().to_string();
        assert_eq!(stored("Ada"), (Some(key), Some(png), "curious".to_owned()));
        assert_eq!(stored("Bob"), (None, None, "wise".to_owned()));
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('personas') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            columns.iter().rev().take(3).collect::<Vec<_>>(),
            ["deleted_at", "picture_png", "picture_key"],
            "{columns:?}"
        );
    }

    #[test]
    fn v17_prevents_raw_deletion_of_the_default_sampling_preset() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 16);
        run_migrations(&conn).unwrap();

        let id = adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID.to_string();
        let error = conn
            .execute("DELETE FROM sampling_presets WHERE id = ?1", [&id])
            .unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER
        );
        assert!(
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sampling_presets WHERE id = ?1)",
                [&id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
        );
    }

    #[test]
    fn opening_an_older_schema_for_reading_refuses_and_leaves_it_unmigrated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        run_migrations_through(&Connection::open(&path).unwrap(), 11);

        let error = crate::db::Database::open_for_reading(&path, None)
            .err()
            .expect("an older schema is refused");

        assert!(
            matches!(
                error,
                crate::error::DbError::SchemaOutdated {
                    found: 11,
                    current: CURRENT_VERSION,
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("run any writing admc command"),
            "{error}"
        );
        let version: i64 = Connection::open(&path)
            .unwrap()
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, 11, "reading must not migrate");
    }

    #[test]
    fn opening_a_current_schema_for_reading_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(crate::db::Database::open(&path, None).unwrap());

        let db = crate::db::Database::open_for_reading(&path, None).expect("current schema opens");

        assert!(db.list_sessions().unwrap().is_empty());
    }

    /// Applies and stamps migrations 1 through `version`, as an older build would have left them.
    pub(super) fn run_migrations_through(conn: &Connection, version: i64) {
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        for (target, step) in super::MIGRATIONS.iter().filter(|(v, _)| *v <= version) {
            step.run(*target, conn, &MigrationInputs::default())
                .unwrap();
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![target],
            )
            .unwrap();
        }
    }

    #[test]
    fn a_solo_chat_of_every_earlier_schema_keeps_its_character() {
        /// The version that moves a solo chat's character out of `sessions`.
        const CAST_HOLDS_SOLO_CHARACTER: i64 = 28;
        for version in 1..CAST_HOLDS_SOLO_CHARACTER {
            let conn = Connection::open_in_memory().unwrap();
            run_migrations_through(&conn, version);
            conn.execute_batch(if version < 22 {
                "INSERT INTO characters (slug, name, created_at, updated_at)
                 VALUES ('ada', 'Ada', 'then', 'then');
                 INSERT INTO sessions (id, character, created_at, updated_at)
                 VALUES ('solo', 'ada', 'then', 'then');"
            } else {
                "INSERT INTO characters (id, name, name_key, created_at, updated_at)
                 VALUES ('ada', 'Ada', 'ada', 'then', 'then');
                 INSERT INTO sessions (id, character_id, created_at, updated_at)
                 VALUES ('solo', 'ada', 'then', 'then');"
            })
            .unwrap();

            run_migrations(&conn).unwrap();

            let names: Vec<String> = stored_casts(&conn)
                .into_iter()
                .map(|(_, cast)| cast)
                .collect();
            assert!(
                matches!(names.as_slice(), [only] if only.starts_with("Ada ")),
                "schema {version}: {names:?}"
            );
        }
    }

    /// Each session's id and its cast, as "name talkativeness" in attaching order.
    fn stored_casts(conn: &Connection) -> Vec<(String, String)> {
        conn.prepare(
            "SELECT s.id, COALESCE(group_concat(c.name || ' ' || m.talkativeness, ', '
                 ORDER BY m.attach_index), '')
             FROM sessions s
             LEFT JOIN session_characters m ON m.session_id = s.id
             LEFT JOIN characters c ON c.id = m.character_id
             GROUP BY s.id ORDER BY s.rowid",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    #[test]
    fn v30_moves_a_pinned_note_to_depth_0_and_keeps_the_depth_of_the_others() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 29);
        conn.execute_batch(
            "INSERT INTO sessions (id, author_note_depth, author_note_at_top, created_at, updated_at)
             VALUES ('pinned', 7, 1, 'then', 'then'), ('deep', 7, 0, 'then', 'then');
             INSERT INTO characters (id, name, name_key, author_note_depth, author_note_at_top,
                 created_at, updated_at)
             VALUES ('pinned', 'A', 'a', 7, 1, 'then', 'then'), ('deep', 'B', 'b', 7, 0, 'then', 'then');",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        for table in ["sessions", "characters"] {
            let depths: Vec<(String, i64)> = conn
                .prepare(&format!(
                    "SELECT id, author_note_depth FROM {table} ORDER BY id"
                ))
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(
                depths,
                [("deep".to_owned(), 7), ("pinned".to_owned(), 0)],
                "{table}"
            );
        }
    }

    #[test]
    fn v29_preserves_live_personas_and_session_links() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 28);
        conn.execute_batch(
            "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at)
            VALUES ('me', 'Me', 'me', 'Writer', 'then', 'then');
            INSERT INTO sessions (id, persona_id, created_at, updated_at)
            VALUES ('chat', 'me', 'then', 'then');",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let description: String = conn
            .query_row(
                "SELECT persona FROM personas p JOIN sessions s ON s.persona_id = p.id
                 WHERE p.deleted_at IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(description, "Writer");
    }

    #[test]
    fn v28_keeps_the_characters_each_session_was_shown_with() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 27);
        // Foreign keys are off for the one column that names no stored character.
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO characters (id, name, name_key, created_at, updated_at, deleted_at) VALUES
                 ('ada', 'Ada', 'ada', 'then', 'then', NULL),
                 ('bob', 'Bob', 'bob', 'then', 'then', NULL),
                 ('gone', 'Gone', 'gone', 'then', 'then', 'then');
             INSERT INTO sessions (id, display_name, character_id, created_at, updated_at) VALUES
                 ('empty', 'Assistant', NULL, 'then', 'then'),
                 ('both', 'Ada', 'ada', 'then', 'then'),
                 ('column only', 'Ada', 'ada', 'then', 'then'),
                 ('deleted', 'Gone', 'gone', 'then', 'then'),
                 ('cast only', 'Ada', NULL, 'then', 'then'),
                 ('disagreeing', 'Ada', 'ada', 'then', 'then'),
                 ('group', 'Bob, Ada', NULL, 'then', 'then'),
                 ('group with a stale column', 'Bob, Gone', 'ada', 'then', 'then'),
                 ('dangling', 'Nobody', 'nobody', 'then', 'then'),
                 ('dangling again', 'Nobody', 'nobody', 'then', 'then');
             INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness)
             VALUES
                 ('both', 'ada', 0, 0.25),
                 ('cast only', 'ada', 1, 0.75),
                 ('disagreeing', 'bob', 0, 0.75),
                 ('group', 'bob', 0, 0.25), ('group', 'ada', 1, 0.75),
                 ('group with a stale column', 'bob', 0, 0.25),
                 ('group with a stale column', 'gone', 1, 0.75);
             INSERT INTO messages (id, session_id, role, content, timestamp) VALUES
                 (0, 'disagreeing', 'user', 'Hello.', 'then');
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        assert_eq!(
            stored_casts(&conn),
            [
                ("empty", ""),
                ("both", "Ada 0.25"),
                ("column only", "Ada 0.5"),
                ("deleted", "Gone 0.5"),
                ("cast only", "Ada 0.75"),
                ("disagreeing", "Ada 0.5"),
                ("group", "Bob 0.25, Ada 0.75"),
                ("group with a stale column", "Bob 0.25, Gone 0.75"),
                ("dangling", "Nobody 0.5"),
                ("dangling again", "Nobody 0.5"),
            ]
            .map(|(session, cast)| (session.to_owned(), cast.to_owned()))
        );
        let live: Vec<String> = conn
            .prepare("SELECT name FROM characters WHERE deleted_at IS NULL ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(live, ["Ada", "Bob"]);
        let kept: (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM messages),
                        (SELECT COUNT(*) FROM pragma_foreign_key_check)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept, (1, 0), "messages, broken links");
    }

    #[test]
    fn v10_dismissed_template_prompts_rejects_null_hash() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let result = conn.execute(
            "INSERT INTO dismissed_template_prompts (template_hash, dismissed_at) VALUES (NULL, 1)",
            [],
        );
        assert!(
            result.is_err(),
            "NULL template_hash must be rejected after v10"
        );

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM dismissed_template_prompts",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn v10_preserves_existing_non_null_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        for v in 1..=9i64 {
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![v],
            )
            .unwrap();
        }
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        super::run_step(&conn, 5).unwrap();
        super::v6::migrate(&conn).unwrap();
        super::v7::migrate(&conn).unwrap();
        super::run_step(&conn, 8).unwrap();
        super::v9::migrate(&conn).unwrap();

        conn.execute(
            "INSERT INTO dismissed_template_prompts (template_hash, dismissed_at) VALUES ('abc', 1)",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM dismissed_template_prompts WHERE template_hash = 'abc'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "non-NULL row must survive v10");
    }

    #[test]
    fn v10_drops_null_keyed_rows_from_buggy_v4_window() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        for v in 1..=9i64 {
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![v],
            )
            .unwrap();
        }
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        super::run_step(&conn, 5).unwrap();
        super::v6::migrate(&conn).unwrap();
        super::v7::migrate(&conn).unwrap();
        super::run_step(&conn, 8).unwrap();
        super::v9::migrate(&conn).unwrap();

        conn.execute(
            "INSERT INTO dismissed_template_prompts (template_hash, dismissed_at) VALUES (NULL, 1)",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM dismissed_template_prompts",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "NULL-keyed row must be dropped by v10 copy step");
    }

    #[test]
    fn v7_migration_is_idempotent_when_fts_already_exists() {
        // Simulate a database from the old intermediate build where FTS was
        // stamped as schema version 5. The table and triggers already exist;
        // the current runner must apply v6/v7/v8/v9 without failing.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL);")
            .unwrap();
        // Run v1-v5 to get the full base schema including session_characters,
        // which v8 requires when it later runs UPDATE session_characters.
        super::run_step(&conn, 1).unwrap();
        super::run_step(&conn, 2).unwrap();
        super::run_step(&conn, 3).unwrap();
        super::run_step(&conn, 4).unwrap();
        super::run_step(&conn, 5).unwrap();
        // Stamp versions 1-5 as if the old intermediate build ran v5=FTS.
        for v in 1..=5i64 {
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                rusqlite::params![v],
            )
            .unwrap();
        }
        // Create the FTS table and triggers manually (as the old build did under v5).
        conn.execute_batch(
            "CREATE VIRTUAL TABLE messages_fts USING fts5(
                 content,
                 content='messages',
                 content_rowid='rowid',
                 tokenize='unicode61 remove_diacritics 2'
             );
             CREATE TRIGGER messages_fts_ai AFTER INSERT ON messages BEGIN
                 INSERT INTO messages_fts(rowid, content) VALUES (new.rowid, new.content);
             END;
             CREATE TRIGGER messages_fts_ad AFTER DELETE ON messages BEGIN
                 INSERT INTO messages_fts(messages_fts, rowid, content)
                 VALUES('delete', old.rowid, old.content);
             END;
             CREATE TRIGGER messages_fts_au AFTER UPDATE OF content ON messages BEGIN
                 INSERT INTO messages_fts(messages_fts, rowid, content)
                 VALUES('delete', old.rowid, old.content);
                 INSERT INTO messages_fts(rowid, content)
                 VALUES (new.rowid, new.content);
             END;",
        )
        .unwrap();

        // run_migrations must succeed even though v7 DDL already exists.
        run_migrations(&conn).unwrap();

        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::CURRENT_VERSION);

        let table_exists: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='messages_fts'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(table_exists);
    }
}
