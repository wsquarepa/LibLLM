//! v26 brings the sampling presets under ADR-0018's naming rule, as v23 did the other preset
//! kinds, and stores every preset kind's folded name in a column with no default, so a write
//! that leaves the folded name out fails instead of storing an empty one.
//!
//! SQLite cannot drop a column default, so each preset table is rebuilt with its rows, its
//! triggers and a unique index on the folded name. The sampling names are made distinct as v23
//! makes the others' (see its module documentation), with the Default sampling preset as the
//! kind's one built-in; each changed name is logged. The other kinds' names are copied as they
//! are, since v23 already made them distinct.

use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::text::folded_name;
use rusqlite::{Connection, params};

use super::v23;
use crate::error::{Result, query_error};

pub(super) const VERSION: i64 = 26;

/// A preset table as this schema rebuilds it.
struct PresetTable {
    /// The kind's name, which prefixes its table, index and log fields.
    kind: &'static str,
    /// The definitions of the columns after `id`, `name` and `name_key`.
    content_definitions: &'static str,
    /// The names of those columns.
    content_columns: &'static str,
}

const SAMPLING: PresetTable = PresetTable {
    kind: "sampling",
    content_definitions: "temperature REAL NOT NULL,
        top_k INTEGER NOT NULL,
        top_p REAL NOT NULL,
        min_p REAL NOT NULL,
        repeat_last_n INTEGER NOT NULL,
        repeat_penalty REAL NOT NULL,
        max_tokens INTEGER NOT NULL",
    content_columns: "temperature, top_k, top_p, min_p, repeat_last_n, repeat_penalty, max_tokens",
};

const KEYED: [PresetTable; 3] = [
    PresetTable {
        kind: "instruct",
        content_definitions: "input_sequence TEXT NOT NULL,
            output_sequence TEXT NOT NULL,
            system_sequence TEXT NOT NULL,
            input_suffix TEXT NOT NULL,
            output_suffix TEXT NOT NULL,
            system_suffix TEXT NOT NULL,
            first_input_sequence TEXT NOT NULL,
            last_input_sequence TEXT NOT NULL,
            first_output_sequence TEXT NOT NULL,
            last_output_sequence TEXT NOT NULL,
            separator_sequence TEXT NOT NULL,
            stop_sequence TEXT NOT NULL,
            system_same_as_user INTEGER NOT NULL,
            sequences_as_stop_strings INTEGER NOT NULL",
        content_columns: "input_sequence, output_sequence, system_sequence, input_suffix,
            output_suffix, system_suffix, first_input_sequence, last_input_sequence,
            first_output_sequence, last_output_sequence, separator_sequence, stop_sequence,
            system_same_as_user, sequences_as_stop_strings",
    },
    PresetTable {
        kind: "context",
        content_definitions: "story_string TEXT NOT NULL",
        content_columns: "story_string",
    },
    PresetTable {
        kind: "reasoning",
        content_definitions: "prefix TEXT NOT NULL, suffix TEXT NOT NULL",
        content_columns: "prefix, suffix",
    },
];

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    let sampling_names = sampling_names(conn)?;
    rebuild(conn, &SAMPLING, |conn, new_table| {
        for (id, old_name, name) in &sampling_names {
            if name != old_name {
                tracing::warn!(
                    kind = SAMPLING.kind,
                    old_name = %old_name,
                    new_name = %name,
                    "preset_migration.renamed"
                );
            }
            conn.execute(
                &format!(
                    "INSERT INTO {new_table} (id, name, name_key, {columns})
                     SELECT id, ?1, ?2, {columns} FROM sampling_presets WHERE id = ?3",
                    columns = SAMPLING.content_columns
                ),
                params![name, folded_name(name), id],
            )
            .map_err(query_error(format_args!(
                "failed to copy sampling preset {id}"
            )))?;
        }
        Ok(())
    })?;
    for table in &KEYED {
        rebuild(conn, table, |conn, new_table| {
            conn.execute_batch(&format!(
                "INSERT INTO {new_table} (id, name, name_key, {columns})
                 SELECT id, name, name_key, {columns} FROM {kind}_presets",
                columns = table.content_columns,
                kind = table.kind
            ))
            .map_err(query_error(format_args!(
                "failed to copy the {} presets",
                table.kind
            )))
        })?;
    }
    Ok(())
}

/// Each sampling preset's id, stored name and the name it is stored under from now on.
fn sampling_names(conn: &Connection) -> Result<Vec<(String, String, String)>> {
    let rows: Vec<(String, String)> = conn
        .prepare("SELECT id, name FROM sampling_presets ORDER BY name, id")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(query_error("failed to read the sampling preset names"))?;
    let built_in = DEFAULT_SAMPLING_PRESET_ID.to_string();
    let names: Vec<(&str, bool)> = rows
        .iter()
        .map(|(id, name)| (name.as_str(), *id == built_in))
        .collect();
    let distinct = v23::distinct_names(&names);
    Ok(rows
        .into_iter()
        .zip(distinct)
        .map(|((id, old_name), name)| (id, old_name, name))
        .collect())
}

/// Replaces `{kind}_presets` with a table of the same rows whose `name_key` has no default, and
/// keeps its triggers. `copy` fills the new table, named by its second argument.
fn rebuild(
    conn: &Connection,
    table: &PresetTable,
    copy: impl FnOnce(&Connection, &str) -> Result<()>,
) -> Result<()> {
    let kind = table.kind;
    let old_table = format!("{kind}_presets");
    let new_table = format!("{kind}_presets_v{VERSION}");
    let triggers: Vec<String> = conn
        .prepare("SELECT sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?1")
        .and_then(|mut statement| {
            statement
                .query_map([&old_table], |row| row.get(0))?
                .collect()
        })
        .map_err(query_error(format_args!(
            "failed to read the triggers of the {kind} presets"
        )))?;
    conn.execute_batch(&format!(
        "CREATE TABLE {new_table} (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            name_key TEXT NOT NULL,
            {definitions}
        );",
        definitions = table.content_definitions
    ))
    .map_err(query_error(format_args!(
        "failed to create the new {kind} preset table"
    )))?;
    copy(conn, &new_table)?;
    conn.execute_batch(&format!(
        "DROP TABLE {old_table};
         ALTER TABLE {new_table} RENAME TO {old_table};
         CREATE UNIQUE INDEX idx_{old_table}_name_key ON {old_table}(name_key);"
    ))
    .map_err(query_error(format_args!(
        "failed to replace the {kind} preset table"
    )))?;
    for trigger in triggers {
        conn.execute_batch(&trigger)
            .map_err(query_error(format_args!(
                "failed to restore a trigger of the {kind} presets"
            )))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
    use rusqlite::Connection;

    use super::{KEYED, SAMPLING};
    use crate::db::migrations::run_migrations;
    use crate::db::migrations::tests::run_migrations_through;

    fn insert_sampling(conn: &Connection, id: &str, name: &str) {
        conn.execute(
            "INSERT INTO sampling_presets (id, name, temperature, top_k, top_p, min_p,
                 repeat_last_n, repeat_penalty, max_tokens)
             VALUES (?1, ?2, 0.8, 40, 0.95, 0.05, 64, 1.0, -1)",
            [id, name],
        )
        .unwrap();
    }

    fn sampling_names(conn: &Connection) -> Vec<(String, String, String)> {
        conn.prepare("SELECT id, name, name_key FROM sampling_presets ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn sampling_names_are_trimmed_and_made_distinct_ignoring_case() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, super::VERSION - 1);
        insert_sampling(&conn, "a", "default");
        insert_sampling(&conn, "b", " Warm ");
        insert_sampling(&conn, "c", "warm");
        insert_sampling(&conn, "d", "  ");

        run_migrations(&conn).unwrap();

        let named = |id: &str, name: &str| (id.to_owned(), name.to_owned(), name.to_lowercase());
        assert_eq!(
            sampling_names(&conn),
            [
                named(&DEFAULT_SAMPLING_PRESET_ID.to_string(), "Default"),
                named("a", "default (2)"),
                named("b", "Warm"),
                named("c", "warm (2)"),
                named("d", "Unnamed"),
            ]
        );
    }

    #[test]
    fn every_preset_table_refuses_a_row_without_a_folded_name_or_with_a_taken_one() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        for kind in std::iter::once(SAMPLING.kind).chain(KEYED.iter().map(|table| table.kind)) {
            let missing = conn
                .execute(
                    &format!("INSERT INTO {kind}_presets (id, name) VALUES ('twin', 'Twin')"),
                    [],
                )
                .unwrap_err()
                .to_string();
            let taken = conn
                .execute_batch(&format!(
                    "CREATE TEMP TABLE copy AS SELECT * FROM {kind}_presets LIMIT 1;
                     UPDATE temp.copy SET id = 'twin';
                     INSERT INTO {kind}_presets SELECT * FROM temp.copy;"
                ))
                .unwrap_err()
                .to_string();
            conn.execute_batch("DROP TABLE temp.copy").unwrap();

            assert!(
                missing.contains(&format!(
                    "NOT NULL constraint failed: {kind}_presets.name_key"
                )),
                "{kind}: {missing}"
            );
            assert!(
                taken.contains(&format!(
                    "UNIQUE constraint failed: {kind}_presets.name_key"
                )),
                "{kind}: {taken}"
            );
        }
    }

    #[test]
    fn the_rebuilt_tables_keep_their_triggers_and_session_links() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, super::VERSION - 1);
        let triggers = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' ORDER BY name")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = triggers(&conn);

        run_migrations(&conn).unwrap();

        assert_eq!(triggers(&conn), before);
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        let violations: i64 = conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }
}
