//! v18 keys system prompts by UUID, with a name unique ignoring case (ADR-0018), and seeds the
//! built-ins Assistant and Roleplay at their fixed UUIDs.
//!
//! The 3.x file-to-database tool keyed prompts by raw file stem, so, as ADR-0018 records, two
//! rows can share a folded name, one can take a built-in's name, and a name can be blank. A blank
//! name becomes the prompt's old slug, trimmed, and a name whose folded form a built-in or an
//! earlier row already has gets the first free " (2)", " (3)" suffix; the renames are counted in
//! one warning.

use std::collections::HashSet;

use adamantine_core::session::now_iso8601;
use adamantine_core::system_prompt::{
    ASSISTANT_SYSTEM_PROMPT_ID, ASSISTANT_SYSTEM_PROMPT_NAME, ROLEPLAY_SYSTEM_PROMPT_ID,
    ROLEPLAY_SYSTEM_PROMPT_NAME,
};
use adamantine_core::text::{first_free_name, folded_name};
use rusqlite::{Connection, params};
use uuid::Uuid;

use super::{migrated_id, query_error};
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 18;

/// The slug each built-in was stored under, with the UUID and name it takes. The row with that
/// slug becomes the built-in whatever its stored built-in flag says.
const BUILT_INS: [(&str, Uuid, &str); 2] = [
    (
        "assistant",
        ASSISTANT_SYSTEM_PROMPT_ID,
        ASSISTANT_SYSTEM_PROMPT_NAME,
    ),
    (
        "roleplay",
        ROLEPLAY_SYSTEM_PROMPT_ID,
        ROLEPLAY_SYSTEM_PROMPT_NAME,
    ),
];

/// A prompt row as the slug-keyed table held it, or as it is seeded.
struct PromptRow {
    id: Uuid,
    name: String,
    content: String,
    builtin: bool,
    created_at: String,
    updated_at: String,
}

/// The UUID, name and built-in flag of the prompt stored under `slug` as `name`: a built-in's own
/// name, or the name trimmed, or the slug trimmed when that leaves nothing. Two prompts can still
/// share a folded name here; [`make_names_distinct`] settles that.
fn identity(slug: &str, name: &str) -> (Uuid, String, bool) {
    match BUILT_INS.iter().find(|(built_in, _, _)| *built_in == slug) {
        Some(&(_, id, built_in_name)) => (id, built_in_name.to_owned(), true),
        None => {
            let name = match name.trim() {
                "" => slug.trim(),
                trimmed => trimmed,
            };
            (migrated_id("system-prompt", slug), name.to_owned(), false)
        }
    }
}

/// Gives each prompt in `rows` that is not a built-in, in order, the first " (2)", " (3)" suffix
/// whose folded form no built-in and no earlier row has, when its own folded form is taken.
/// Returns how many were suffixed.
fn make_names_distinct(rows: &mut [PromptRow]) -> usize {
    let mut taken: HashSet<String> = BUILT_INS
        .iter()
        .map(|(_, _, name)| folded_name(name))
        .collect();
    let mut renamed = 0;
    for row in rows.iter_mut().filter(|row| !row.builtin) {
        let base = &row.name;
        let name = first_free_name(
            base.clone(),
            |number| format!("{base} ({number})"),
            |name| taken.contains(&folded_name(name)),
        );
        taken.insert(folded_name(&name));
        if name != *base {
            renamed += 1;
            row.name = name;
        }
    }
    renamed
}

fn slug_keyed_rows(conn: &Connection) -> Result<Vec<PromptRow>> {
    let mut statement = conn
        .prepare(
            "SELECT slug, name, content, created_at, updated_at FROM system_prompts ORDER BY rowid",
        )
        .map_err(query_error(
            "failed to prepare reading the slug-keyed system prompts",
        ))?;
    statement
        .query_map([], |row| {
            let slug: String = row.get(0)?;
            let name: String = row.get(1)?;
            let (id, name, builtin) = identity(&slug, &name);
            Ok(PromptRow {
                id,
                name,
                content: row.get(2)?,
                builtin,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(query_error("failed to read the slug-keyed system prompts"))
}

/// The built-ins no row was stored for, with empty content.
fn missing_built_ins(rows: &[PromptRow]) -> Vec<PromptRow> {
    let now = now_iso8601();
    BUILT_INS
        .iter()
        .filter(|(_, id, _)| !rows.iter().any(|row| row.id == *id))
        .map(|&(_, id, name)| PromptRow {
            id,
            name: name.to_owned(),
            content: String::new(),
            builtin: true,
            created_at: now.clone(),
            updated_at: now.clone(),
        })
        .collect()
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    let mut rows = slug_keyed_rows(conn)?;
    rows.extend(missing_built_ins(&rows));
    let renamed = make_names_distinct(&mut rows);
    if renamed > 0 {
        tracing::warn!(renamed, "system_prompt_migration.names_suffixed");
    }
    conn.execute_batch(
        "DROP TABLE system_prompts;
         CREATE TABLE system_prompts (
             id TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             name_folded TEXT NOT NULL,
             content TEXT NOT NULL,
             builtin INTEGER NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );
         CREATE UNIQUE INDEX idx_system_prompts_name_folded ON system_prompts(name_folded);
         CREATE TRIGGER keep_built_in_system_prompts BEFORE DELETE ON system_prompts
         WHEN OLD.builtin
         BEGIN
             SELECT RAISE(ABORT, 'a built-in system prompt cannot be deleted');
         END;",
    )
    .map_err(query_error("failed to rebuild the system prompt table"))?;
    for row in rows {
        conn.execute(
            "INSERT INTO system_prompts
                 (id, name, name_folded, content, builtin, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.id.to_string(),
                row.name,
                folded_name(&row.name),
                row.content,
                row.builtin,
                row.created_at,
                row.updated_at,
            ],
        )
        .map_err(|source| DbError::Query {
            context: format!(
                "failed to store system prompt {} named {:?}",
                row.id, row.name
            ),
            source,
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::system_prompt::{
        ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID, SystemPrompt,
    };
    use rusqlite::{Connection, params};
    use uuid::uuid;

    use crate::db::migrations::run_migrations;
    use crate::db::migrations::tests::run_migrations_through;
    use crate::db::prompts;

    fn insert_v17_prompt(conn: &Connection, slug: &str, name: &str, content: &str, builtin: bool) {
        conn.execute(
            "INSERT INTO system_prompts (slug, name, content, builtin, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'then', 'then')",
            params![slug, name, content, builtin],
        )
        .unwrap();
    }

    #[test]
    fn prompts_are_rekeyed_by_uuid_and_the_built_ins_are_named_and_completed() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 17);
        insert_v17_prompt(&conn, "roleplay", "roleplay", "Stay in character.", false);
        insert_v17_prompt(&conn, "night-watch", "Night Watch", "Keep watch.", false);
        insert_v17_prompt(&conn, "muse", "Muse", "Be poetic.", false);
        insert_v17_prompt(&conn, "old-builtin", " Old ", "Retired.", true);

        run_migrations(&conn).unwrap();

        let prompt = |id, name: &str, content: &str, builtin| SystemPrompt {
            id,
            name: name.to_owned(),
            content: content.to_owned(),
            builtin,
        };
        assert_eq!(
            prompts::list(&conn).unwrap(),
            [
                prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "", true),
                prompt(
                    ROLEPLAY_SYSTEM_PROMPT_ID,
                    "Roleplay",
                    "Stay in character.",
                    true
                ),
                // UUIDv5 of the application namespace and "system-prompt:<slug>".
                prompt(
                    uuid!("1535672d-7a10-59a2-91be-b19d313adf71"),
                    "Muse",
                    "Be poetic.",
                    false
                ),
                prompt(
                    uuid!("a7a9e22a-cc84-5163-a630-ebb919fbefd6"),
                    "Night Watch",
                    "Keep watch.",
                    false
                ),
                prompt(
                    uuid!("03f68543-3893-511e-8e4f-423e4cb58d4a"),
                    "Old",
                    "Retired.",
                    false
                ),
            ]
        );
    }

    #[test]
    fn prompts_the_3x_migrate_tool_keyed_by_file_stem_get_distinct_names_that_are_never_blank() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 17);
        // The 3.x `migrate` tool keyed prompts by their file stem, so two rows can share a name,
        // take a built-in's name, or have a blank one.
        insert_v17_prompt(&conn, "muse", "Muse", "From muse.prompt.", false);
        insert_v17_prompt(&conn, "Muse", "muse", "From Muse.prompt.", false);
        insert_v17_prompt(&conn, "muse-old", " MUSE ", "From muse-old.prompt.", false);
        insert_v17_prompt(
            &conn,
            "my-assistant",
            "assistant",
            "From my-assistant.",
            false,
        );
        insert_v17_prompt(
            &conn,
            " padded stem ",
            "  ",
            "From  padded stem .prompt.",
            false,
        );

        run_migrations(&conn).unwrap();

        let named: Vec<(String, String)> = prompts::list(&conn)
            .unwrap()
            .into_iter()
            .filter(|prompt| !prompt.builtin)
            .map(|prompt| (prompt.content, prompt.name))
            .collect();
        let expected = [
            ("From my-assistant.", "assistant (2)"),
            ("From muse.prompt.", "Muse"),
            ("From Muse.prompt.", "muse (2)"),
            ("From muse-old.prompt.", "MUSE (3)"),
            ("From  padded stem .prompt.", "padded stem"),
        ];
        assert_eq!(
            named,
            expected.map(|(content, name)| (content.to_owned(), name.to_owned()))
        );
    }

    #[test]
    fn the_database_refuses_to_delete_a_built_in() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let muse = uuid::Uuid::new_v4();
        conn.execute(
            "INSERT INTO system_prompts
                 (id, name, name_folded, content, builtin, created_at, updated_at)
             VALUES (?1, 'Muse', 'muse', '', 0, 'now', 'now')",
            [muse.to_string()],
        )
        .unwrap();
        let delete = |id: uuid::Uuid| {
            conn.execute("DELETE FROM system_prompts WHERE id = ?1", [id.to_string()])
        };

        for built_in in [ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID] {
            let error = delete(built_in).expect_err("a built-in is kept");
            assert!(error.to_string().contains("cannot be deleted"), "{error}");
        }
        assert_eq!(delete(muse).unwrap(), 1);
    }
}
