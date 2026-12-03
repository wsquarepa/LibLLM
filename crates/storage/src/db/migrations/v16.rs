//! v16 moves the instruct, context and reasoning presets into the database: one table per kind,
//! holding the built-ins and the user's imported preset files.
//!
//! The rows are written as this schema had them, with the fields v23 drops left blank: nothing
//! reads those fields before v23 drops them.

use adamantine_core::preset::{
    ContextPreset, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, InstructPreset,
    OFF_REASONING_PRESET_ID, ReasoningPreset, Stored, builtin_context_presets,
    builtin_instruct_presets, builtin_reasoning_presets, imported_rows,
};
use rusqlite::{Connection, params};
use uuid::Uuid;

use super::MigrationInputs;
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 16;

pub(super) fn migrate(conn: &Connection, inputs: &MigrationInputs) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE instruct_presets (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL UNIQUE,
            input_sequence TEXT NOT NULL,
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
            wrap INTEGER NOT NULL,
            system_same_as_user INTEGER NOT NULL,
            sequences_as_stop_strings INTEGER NOT NULL
        );
        CREATE TABLE context_presets (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL UNIQUE,
            story_string TEXT NOT NULL,
            example_separator TEXT NOT NULL,
            chat_start TEXT NOT NULL
        );
        CREATE TABLE reasoning_presets (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL UNIQUE,
            prefix TEXT NOT NULL,
            suffix TEXT NOT NULL,
            separator TEXT NOT NULL
        );",
    )
    .map_err(|source| DbError::Query {
        context: "failed to create the preset tables".to_owned(),
        source,
    })?;

    keep_default(conn, "instruct", DEFAULT_INSTRUCT_PRESET_ID)?;
    keep_default(conn, "context", DEFAULT_CONTEXT_PRESET_ID)?;
    keep_default(conn, "reasoning", OFF_REASONING_PRESET_ID)?;

    let files = &inputs.preset_files;
    for row in imported_rows(builtin_instruct_presets(), files.instruct.clone()) {
        insert_instruct(conn, &row)?;
    }
    for row in imported_rows(builtin_context_presets(), files.context.clone()) {
        insert_context(conn, &row)?;
    }
    for row in imported_rows(builtin_reasoning_presets(), files.reasoning.clone()) {
        insert_reasoning(conn, &row)?;
    }
    Ok(())
}

fn insert_instruct(conn: &Connection, stored: &Stored<InstructPreset>) -> Result<()> {
    let Stored { id, preset } = stored;
    let stop_sequence =
        serde_json::to_string(&preset.stop_sequence).map_err(|source| DbError::Json {
            context: format!("failed to encode the stop sequence of instruct preset {id}"),
            source: source.into(),
        })?;
    conn.execute(
        "INSERT INTO instruct_presets
             (id, name, input_sequence, output_sequence, system_sequence, input_suffix,
              output_suffix, system_suffix, first_input_sequence, last_input_sequence,
              first_output_sequence, last_output_sequence, separator_sequence, stop_sequence,
              wrap, system_same_as_user, sequences_as_stop_strings)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15, ?16)",
        params![
            id.to_string(),
            preset.name,
            preset.input_sequence,
            preset.output_sequence,
            preset.system_sequence,
            preset.input_suffix,
            preset.output_suffix,
            preset.system_suffix,
            preset.first_input_sequence,
            preset.last_input_sequence,
            preset.first_output_sequence,
            preset.last_output_sequence,
            preset.separator_sequence,
            stop_sequence,
            preset.system_same_as_user,
            preset.sequences_as_stop_strings,
        ],
    )
    .map_err(|source| DbError::Query {
        context: format!(
            "failed to insert instruct preset {id} named {:?}",
            preset.name
        ),
        source,
    })?;
    Ok(())
}

fn insert_context(conn: &Connection, stored: &Stored<ContextPreset>) -> Result<()> {
    let Stored { id, preset } = stored;
    conn.execute(
        "INSERT INTO context_presets (id, name, story_string, example_separator, chat_start)
         VALUES (?1, ?2, ?3, '', '')",
        params![id.to_string(), preset.name, preset.story_string],
    )
    .map_err(|source| DbError::Query {
        context: format!(
            "failed to insert context preset {id} named {:?}",
            preset.name
        ),
        source,
    })?;
    Ok(())
}

fn insert_reasoning(conn: &Connection, stored: &Stored<ReasoningPreset>) -> Result<()> {
    let Stored { id, preset } = stored;
    conn.execute(
        "INSERT INTO reasoning_presets (id, name, prefix, suffix, separator)
         VALUES (?1, ?2, ?3, ?4, '')",
        params![id.to_string(), preset.name, preset.prefix, preset.suffix],
    )
    .map_err(|source| DbError::Query {
        context: format!(
            "failed to insert reasoning preset {id} named {:?}",
            preset.name
        ),
        source,
    })?;
    Ok(())
}

/// Makes the database itself refuse to delete the default of `kind`.
fn keep_default(conn: &Connection, kind: &str, id: Uuid) -> Result<()> {
    conn.execute_batch(&format!(
        "CREATE TRIGGER keep_default_{kind}_preset BEFORE DELETE ON {kind}_presets
         WHEN OLD.id = '{id}'
         BEGIN
             SELECT RAISE(ABORT, 'the default {kind} preset cannot be deleted');
         END;",
    ))
    .map_err(|source| DbError::Query {
        context: format!("failed to protect the default {kind} preset"),
        source,
    })
}

#[cfg(test)]
mod tests {
    use adamantine_core::preset::{
        ContextPreset, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, InstructPreset,
        NamedPreset, OFF_REASONING_PRESET_ID, PresetFiles, ReasoningPreset, StopSequence, Stored,
        builtin_context_presets, builtin_instruct_presets, builtin_reasoning_presets, find_by_name,
    };

    use crate::db::{Database, MigrationInputs};

    fn sorted_by_name<T: NamedPreset>(mut rows: Vec<Stored<T>>) -> Vec<Stored<T>> {
        rows.sort_by(|a, b| a.preset.name().cmp(b.preset.name()));
        rows
    }

    #[test]
    fn a_new_database_holds_exactly_the_built_in_presets_as_they_are_bundled() {
        let dir = tempfile::tempdir().unwrap();

        let db = Database::open(&dir.path().join("data.db"), None).unwrap();

        assert_eq!(
            db.list_presets::<InstructPreset>().unwrap(),
            sorted_by_name(builtin_instruct_presets())
        );
        assert_eq!(
            db.list_presets::<ContextPreset>().unwrap(),
            sorted_by_name(builtin_context_presets())
        );
        assert_eq!(
            db.list_presets::<ReasoningPreset>().unwrap(),
            sorted_by_name(builtin_reasoning_presets())
        );
    }

    #[test]
    fn imported_files_become_rows_and_a_built_in_name_keeps_its_identity() {
        let dir = tempfile::tempdir().unwrap();
        let shadow = InstructPreset {
            name: "chatml".to_owned(),
            input_sequence: "<shadow>".to_owned(),
            stop_sequence: StopSequence::Single("</s>".to_owned()),
            ..InstructPreset::default()
        };
        let own = InstructPreset {
            name: "My own".to_owned(),
            stop_sequence: StopSequence::Multiple(vec!["a".to_owned(), "b".to_owned()]),
            sequences_as_stop_strings: true,
            ..InstructPreset::default()
        };
        let inputs = MigrationInputs {
            preset_files: PresetFiles {
                instruct: vec![shadow.clone(), own.clone()],
                reasoning: vec![ReasoningPreset {
                    name: "Quiet".to_owned(),
                    prefix: "<q>".to_owned(),
                    suffix: "</q>".to_owned(),
                }],
                ..PresetFiles::default()
            },
            ..MigrationInputs::default()
        };

        let db = Database::open_with_inputs(&dir.path().join("data.db"), None, &inputs).unwrap();

        let instruct = db.list_presets::<InstructPreset>().unwrap();
        assert_eq!(instruct.len(), builtin_instruct_presets().len() + 1);
        let built_in_id = find_by_name(&builtin_instruct_presets(), "ChatML")
            .unwrap()
            .id;
        let shadowed = instruct.iter().find(|row| row.id == built_in_id).unwrap();
        assert_eq!(
            shadowed.preset,
            InstructPreset {
                name: "ChatML".to_owned(),
                ..shadow
            }
        );
        let imported = instruct
            .iter()
            .find(|row| row.preset.name == "My own")
            .unwrap();
        assert_eq!(imported.preset, own);
        assert!(
            db.list_presets::<ReasoningPreset>()
                .unwrap()
                .iter()
                .any(|row| row.preset.name == "Quiet" && row.preset.prefix == "<q>")
        );
    }

    #[test]
    fn the_default_of_each_kind_cannot_be_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(Database::open(&path, None).unwrap());
        let conn = rusqlite::Connection::open(&path).unwrap();

        for (table, id) in [
            ("instruct_presets", DEFAULT_INSTRUCT_PRESET_ID),
            ("context_presets", DEFAULT_CONTEXT_PRESET_ID),
            ("reasoning_presets", OFF_REASONING_PRESET_ID),
        ] {
            let error = conn
                .execute(&format!("DELETE FROM {table}"), [])
                .unwrap_err();
            assert!(error.to_string().contains("default"), "{table}: {error}");
            let kept: bool = conn
                .query_row(
                    &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?1)"),
                    [id.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(kept, "{table}");
        }
    }
}
