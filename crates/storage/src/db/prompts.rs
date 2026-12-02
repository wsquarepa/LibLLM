//! System prompt rows, keyed by UUID with a name unique ignoring case (ADR-0018).

use adamantine_core::session::now_iso8601;
use adamantine_core::system_prompt::SystemPrompt;
use adamantine_core::text::folded_name;
use rusqlite::{Connection, OptionalExtension, Row, ffi, params};
use uuid::Uuid;

use super::{Database, is_constraint, read_uuid};
use crate::error::{DbError, Result};

const SELECT_PROMPT: &str = "SELECT id, name, content, builtin FROM system_prompts";

fn read_prompt(row: &Row<'_>) -> rusqlite::Result<SystemPrompt> {
    Ok(SystemPrompt {
        id: read_uuid(row, 0)?,
        name: row.get(1)?,
        content: row.get(2)?,
        builtin: row.get(3)?,
    })
}

/// Every prompt, the built-ins first, then by name ignoring case.
pub(super) fn list(conn: &Connection) -> Result<Vec<SystemPrompt>> {
    let mut statement = conn
        .prepare(&format!(
            "{SELECT_PROMPT} ORDER BY builtin DESC, name_folded"
        ))
        .map_err(|source| DbError::Query {
            context: "failed to prepare the system prompt list".to_owned(),
            source,
        })?;
    let prompts = statement
        .query_map([], read_prompt)
        .and_then(Iterator::collect)
        .map_err(|source| DbError::Query {
            context: "failed to list system prompts".to_owned(),
            source,
        })?;
    Ok(prompts)
}

/// The name trimmed. Errors with [`DbError::BlankSystemPromptName`] when nothing is left.
fn trimmed_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DbError::BlankSystemPromptName);
    }
    Ok(name)
}

fn write_error(source: rusqlite::Error, id: Uuid, name: &str, operation: &str) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        DbError::SystemPromptNameInUse {
            name: name.to_owned(),
        }
    } else {
        DbError::Query {
            context: format!("failed to {operation} system prompt {id} named {name:?}"),
            source,
        }
    }
}

fn require_prompt(changed: usize, id: Uuid) -> Result<()> {
    if changed == 0 {
        return Err(DbError::SystemPromptNotFound { id });
    }
    Ok(())
}

impl Database {
    /// Every system prompt, the built-ins first, then by name ignoring case.
    pub fn list_system_prompts(&self) -> Result<Vec<SystemPrompt>> {
        list(&self.conn)
    }

    /// Errors with [`DbError::SystemPromptNotFound`] when no prompt has `id`.
    pub fn load_system_prompt(&self, id: Uuid) -> Result<SystemPrompt> {
        self.conn
            .query_row(
                &format!("{SELECT_PROMPT} WHERE id = ?1"),
                [id.to_string()],
                read_prompt,
            )
            .optional()
            .map_err(|source| DbError::Query {
                context: format!("failed to load system prompt {id}"),
                source,
            })?
            .ok_or(DbError::SystemPromptNotFound { id })
    }

    /// The prompt the session `session_id` links. Errors with [`DbError::SessionNotFound`] when
    /// no session has that id.
    pub fn session_system_prompt(&self, session_id: &str) -> Result<SystemPrompt> {
        self.conn
            .query_row(
                &format!(
                    "{SELECT_PROMPT}
                     WHERE id = (SELECT system_prompt_id FROM sessions WHERE id = ?1)"
                ),
                [session_id],
                read_prompt,
            )
            .optional()
            .map_err(|source| DbError::Query {
                context: format!("failed to load the system prompt of session {session_id}"),
                source,
            })?
            .ok_or_else(|| DbError::SessionNotFound {
                id: session_id.to_owned(),
            })
    }

    /// Stores a prompt that is not a built-in under `id`, with `name` trimmed.
    ///
    /// Errors with [`DbError::BlankSystemPromptName`] when the trimmed name is empty, and with
    /// [`DbError::SystemPromptNameInUse`] when another prompt has it, ignoring case.
    pub fn insert_system_prompt(&self, id: Uuid, name: &str, content: &str) -> Result<()> {
        let name = trimmed_name(name)?;
        let now = now_iso8601();
        self.conn
            .execute(
                "INSERT INTO system_prompts
                     (id, name, name_folded, content, builtin, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
                params![id.to_string(), name, folded_name(name), content, now],
            )
            .map_err(|source| write_error(source, id, name, "insert"))?;
        Ok(())
    }

    /// Replaces the name, trimmed, and the content of the prompt `id`.
    ///
    /// Errors with [`DbError::SystemPromptNotFound`] when no prompt has `id`,
    /// [`DbError::RenameBuiltinSystemPrompt`] when it is a built-in and the trimmed name differs
    /// from its own in any way, [`DbError::BlankSystemPromptName`] when the trimmed name is empty,
    /// and [`DbError::SystemPromptNameInUse`] when another prompt has it, ignoring case.
    pub fn update_system_prompt(&self, id: Uuid, name: &str, content: &str) -> Result<()> {
        let name = trimmed_name(name)?;
        let stored = self.load_system_prompt(id)?;
        if stored.builtin && stored.name != name {
            return Err(DbError::RenameBuiltinSystemPrompt { id });
        }
        let changed = self
            .conn
            .execute(
                "UPDATE system_prompts SET name = ?1, name_folded = ?2, content = ?3, updated_at = ?4
                 WHERE id = ?5",
                params![name, folded_name(name), content, now_iso8601(), id.to_string()],
            )
            .map_err(|source| write_error(source, id, name, "update"))?;
        require_prompt(changed, id)
    }

    /// Errors with [`DbError::SystemPromptNotFound`] when no prompt has `id`, and with
    /// [`DbError::DeleteBuiltinSystemPrompt`] when it is a built-in.
    pub fn delete_system_prompt(&self, id: Uuid) -> Result<()> {
        if self.load_system_prompt(id)?.builtin {
            return Err(DbError::DeleteBuiltinSystemPrompt { id });
        }
        let changed = self
            .conn
            .execute("DELETE FROM system_prompts WHERE id = ?1", [id.to_string()])
            .map_err(|source| DbError::Query {
                context: format!("failed to delete system prompt {id}"),
                source,
            })?;
        require_prompt(changed, id)
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::system_prompt::{
        ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID, SystemPrompt,
    };
    use uuid::Uuid;

    use crate::db::Database;
    use crate::error::DbError;

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        (dir, db)
    }

    fn prompt(id: Uuid, name: &str, content: &str, builtin: bool) -> SystemPrompt {
        SystemPrompt {
            id,
            name: name.to_owned(),
            content: content.to_owned(),
            builtin,
        }
    }

    #[test]
    fn a_new_database_holds_the_empty_built_ins() {
        let (_dir, db) = database();

        assert_eq!(
            db.list_system_prompts().unwrap(),
            [
                prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "", true),
                prompt(ROLEPLAY_SYSTEM_PROMPT_ID, "Roleplay", "", true),
            ]
        );
    }

    #[test]
    fn prompts_are_inserted_updated_and_deleted_by_id_and_listed_after_the_built_ins_by_name() {
        let (_dir, db) = database();
        let zeal = Uuid::new_v4();
        let muse = Uuid::new_v4();

        db.insert_system_prompt(zeal, "zeal", "Be keen.").unwrap();
        db.insert_system_prompt(muse, "  Muse ", "Be poetic.")
            .unwrap();
        db.update_system_prompt(zeal, "Ardour", "Be keener.")
            .unwrap();

        assert_eq!(
            db.load_system_prompt(zeal).unwrap(),
            prompt(zeal, "Ardour", "Be keener.", false)
        );
        let names: Vec<String> = db
            .list_system_prompts()
            .unwrap()
            .into_iter()
            .map(|prompt| prompt.name)
            .collect();
        assert_eq!(names, ["Assistant", "Roleplay", "Ardour", "Muse"]);

        db.delete_system_prompt(zeal).unwrap();

        assert!(matches!(
            db.load_system_prompt(zeal),
            Err(DbError::SystemPromptNotFound { id }) if id == zeal
        ));
        assert!(matches!(
            db.delete_system_prompt(zeal),
            Err(DbError::SystemPromptNotFound { id }) if id == zeal
        ));
    }

    #[test]
    fn a_name_another_prompt_has_ignoring_case_or_a_blank_name_is_refused() {
        let (_dir, db) = database();
        let muse = Uuid::new_v4();
        db.insert_system_prompt(muse, "Muse", "Be poetic.").unwrap();
        let zeal = Uuid::new_v4();
        db.insert_system_prompt(zeal, "Zeal", "Be keen.").unwrap();

        let taken = |result| {
            assert!(
                matches!(&result, Err(DbError::SystemPromptNameInUse { name }) if name == "MUSE"),
                "{result:?}"
            );
        };
        taken(db.insert_system_prompt(Uuid::new_v4(), "MUSE", ""));
        taken(db.update_system_prompt(zeal, " MUSE ", "Be keen."));
        assert!(matches!(
            db.update_system_prompt(zeal, "ASSISTANT", "Be keen."),
            Err(DbError::SystemPromptNameInUse { .. })
        ));
        assert!(matches!(
            db.insert_system_prompt(Uuid::new_v4(), "  ", ""),
            Err(DbError::BlankSystemPromptName)
        ));
        assert!(matches!(
            db.update_system_prompt(zeal, "", "Be keen."),
            Err(DbError::BlankSystemPromptName)
        ));

        db.update_system_prompt(muse, "MUSE", "Be poetic.").unwrap();
        assert_eq!(db.load_system_prompt(muse).unwrap().name, "MUSE");
        assert_eq!(db.load_system_prompt(zeal).unwrap().name, "Zeal");
    }

    #[test]
    fn a_built_in_keeps_its_name_and_its_row_but_its_content_can_change() {
        let (_dir, db) = database();

        db.update_system_prompt(ROLEPLAY_SYSTEM_PROMPT_ID, "Roleplay", "Stay in character.")
            .unwrap();
        for name in ["Story", "roleplay"] {
            let result = db.update_system_prompt(ROLEPLAY_SYSTEM_PROMPT_ID, name, "Changed.");
            assert!(
                matches!(result, Err(DbError::RenameBuiltinSystemPrompt { id }) if id == ROLEPLAY_SYSTEM_PROMPT_ID),
                "{name}: {result:?}"
            );
        }
        let result = db.delete_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID);
        assert!(
            matches!(result, Err(DbError::DeleteBuiltinSystemPrompt { id }) if id == ASSISTANT_SYSTEM_PROMPT_ID),
            "{result:?}"
        );

        assert_eq!(
            db.list_system_prompts().unwrap(),
            [
                prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "", true),
                prompt(
                    ROLEPLAY_SYSTEM_PROMPT_ID,
                    "Roleplay",
                    "Stay in character.",
                    true
                ),
            ]
        );
    }

    #[test]
    fn a_new_session_links_its_types_built_in_and_keeps_the_link_when_saved_or_forked() {
        use adamantine_core::group_chat::CharacterAttachment;
        use adamantine_core::session::{Message, Role, Session};

        let (_dir, mut db) = database();
        let mut plain = Session::default();
        plain
            .tree
            .push(None, Message::new(Role::User, "hi".to_owned()));
        let solo = Session {
            character: Some("ada".to_owned()),
            ..Session::default()
        };
        let cast = Session {
            characters: vec![
                CharacterAttachment::new("ada".to_owned()),
                CharacterAttachment::new("bob".to_owned()),
            ],
            ..Session::default()
        };
        db.insert_session("plain", &plain).unwrap();
        db.insert_session("solo", &solo).unwrap();
        db.insert_session("cast", &cast).unwrap();
        db.save_session("saved-new", &solo).unwrap();
        db.fork_session("plain", "fork", 0, |name| format!("{name} (fork)"))
            .unwrap();
        db.save_session("plain", &solo).unwrap();

        let linked = |id: &str| db.session_system_prompt(id).unwrap().id;
        assert_eq!(
            ["plain", "solo", "cast", "saved-new", "fork"].map(linked),
            [
                ASSISTANT_SYSTEM_PROMPT_ID,
                ROLEPLAY_SYSTEM_PROMPT_ID,
                ROLEPLAY_SYSTEM_PROMPT_ID,
                ROLEPLAY_SYSTEM_PROMPT_ID,
                ASSISTANT_SYSTEM_PROMPT_ID,
            ]
        );
        assert!(matches!(
            db.session_system_prompt("nope"),
            Err(DbError::SessionNotFound { id }) if id == "nope"
        ));
    }
}
