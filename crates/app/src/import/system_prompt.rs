//! The System prompt adapter: a text file whose stem names the prompt.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::system_prompt::{
    ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID, SystemPrompt, SystemPromptFile,
};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::{CharacterPresence, Database};
use uuid::Uuid;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem};

const KIND: ImportKind = ImportKind::SystemPrompt;

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    Ok(ImportItem::SystemPrompt(SystemPromptFile {
        name: file.name_from_stem()?,
        content: file.text()?.to_owned(),
    }))
}

/// A system prompt is keyed by UUID, so any non-empty name can be stored.
pub(super) fn validate_name(_path: &Path, _name: &str) -> Result<(), ImportError> {
    Ok(())
}

/// Names equal ignoring case and surrounding whitespace collide, as storage compares them.
pub(super) fn name_key(name: &str) -> String {
    folded_name(name)
}

fn stored_item(prompt: SystemPrompt) -> StoredItem {
    StoredItem {
        kind: KIND,
        key: prompt.id.to_string(),
        name: prompt.name,
    }
}

#[expect(
    clippy::expect_used,
    reason = "this adapter makes every system prompt's key from its UUID"
)]
fn prompt_id(stored: &StoredItem) -> Uuid {
    Uuid::parse_str(stored.key()).expect("a system prompt's key is its UUID")
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    let key = name_key(name);
    Ok(db
        .list_system_prompts()?
        .into_iter()
        .find(|prompt| name_key(&prompt.name) == key)
        .map(stored_item))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_system_prompts()?
        .iter()
        .map(|prompt| name_key(&prompt.name))
        .collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_system_prompts()?
        .into_iter()
        .map(|prompt| prompt.name)
        .collect())
}

/// The sessions that are given the prompt when theirs is built. A session keeps a copy of its
/// prompt's text, so only a built-in prompt is used, by the sessions without a prompt of their
/// own: Roleplay by those with a character and Assistant by the rest, as
/// `prompt::build_effective_system_prompt` picks them.
pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    match prompt_id(stored) {
        ROLEPLAY_SYSTEM_PROMPT_ID => {
            db.count_sessions_without_own_prompt(CharacterPresence::WithCharacter)
        }
        ASSISTANT_SYSTEM_PROMPT_ID => {
            db.count_sessions_without_own_prompt(CharacterPresence::WithoutCharacter)
        }
        _ => Ok(0),
    }
}

/// Stores the prompt under a new UUID.
pub(super) fn insert(db: &Database, prompt: &SystemPromptFile) -> Result<StoredItem, DbError> {
    let id = Uuid::new_v4();
    db.insert_system_prompt(id, &prompt.name, &prompt.content)?;
    db.load_system_prompt(id).map(stored_item)
}

/// Overwrites the stored prompt's name and content, except that a built-in keeps its name, which
/// the item's equals ignoring case.
pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    prompt: &SystemPromptFile,
) -> Result<(), DbError> {
    let id = prompt_id(stored);
    let name = match id {
        ASSISTANT_SYSTEM_PROMPT_ID | ROLEPLAY_SYSTEM_PROMPT_ID => stored.name(),
        _ => &prompt.name,
    };
    db.update_system_prompt(id, name, &prompt.content)
}
