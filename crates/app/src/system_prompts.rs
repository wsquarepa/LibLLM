//! Operations on the system prompt library (ADR-0018).

use adamantine_core::system_prompt::SystemPrompt;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

/// A stored prompt and the number of sessions that link it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptEntry {
    pub prompt: SystemPrompt,
    pub usage: usize,
}

/// Every prompt, the built-ins first, then by name ignoring case, each with its usage. Returns a
/// database error if the rows cannot be read.
pub fn list(db: &Database) -> Result<Vec<PromptEntry>> {
    let usage = db.count_sessions_by_system_prompt()?;
    Ok(db
        .list_system_prompts()?
        .into_iter()
        .map(|prompt| PromptEntry {
            usage: usage.get(&prompt.id).copied().unwrap_or_default(),
            prompt,
        })
        .collect())
}

/// Stores a prompt that is not a built-in under a new UUID, with `name` trimmed, and returns the
/// UUID. Returns `BlankName` or `NameInUse`.
pub fn create(db: &Database, name: &str, content: &str) -> Result<Uuid> {
    let id = Uuid::new_v4();
    db.insert_system_prompt(id, name, content)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use adamantine_core::session::Session;
    use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};

    use super::*;

    #[test]
    fn the_listing_counts_the_sessions_linking_each_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        let muse = create(&db, " Muse ", "Be a muse.").unwrap();
        let unused = create(&db, "Unused", "").unwrap();
        for id in ["a", "b"] {
            db.insert_session(id, &Session::default(), None).unwrap();
        }
        db.set_session_system_prompt("a", muse).unwrap();

        let usage: Vec<(Uuid, usize)> = list(&db)
            .unwrap()
            .iter()
            .map(|entry| (entry.prompt.id, entry.usage))
            .collect();

        assert_eq!(
            usage,
            [
                (ASSISTANT_SYSTEM_PROMPT_ID, 1),
                (ROLEPLAY_SYSTEM_PROMPT_ID, 0),
                (muse, 1),
                (unused, 0),
            ]
        );
    }
}
