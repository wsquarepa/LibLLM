//! The System prompt adapter: a text file whose stem names the prompt.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::system_prompt::{BUILTIN_ASSISTANT, BUILTIN_ROLEPLAY, SystemPromptFile};
use adamantine_storage::DbError;
use adamantine_storage::db::{CharacterPresence, Database};

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, slug_key};

const KIND: ImportKind = ImportKind::SystemPrompt;

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    Ok(ImportItem::SystemPrompt(SystemPromptFile {
        name: file.name_from_stem()?,
        content: file.text()?.to_owned(),
    }))
}

pub(super) fn validate_name(path: &Path, name: &str) -> Result<(), ImportError> {
    slug_key::validate_name(path, KIND, name)
}

pub(super) fn name_key(name: &str) -> String {
    slug_key::key(name)
}

/// The stored prompts as `(key, name)` pairs.
fn stored(db: &Database) -> Result<Vec<(String, String)>, DbError> {
    Ok(db
        .list_prompts()?
        .into_iter()
        .map(|entry| (entry.slug, entry.name))
        .collect())
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(slug_key::find(KIND, stored(db)?, name))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(stored(db)?.into_iter().map(|(key, _)| key).collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(stored(db)?.into_iter().map(|(_, name)| name).collect())
}

/// The sessions that are given the prompt when theirs is built. A session keeps a copy of its
/// prompt's text, so only a built-in prompt is used, by the sessions without a prompt of their
/// own: Roleplay by those with a character and Assistant by the rest, as
/// `prompt::build_effective_system_prompt` picks them.
pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    match stored.key() {
        BUILTIN_ROLEPLAY => db.count_sessions_without_own_prompt(CharacterPresence::WithCharacter),
        BUILTIN_ASSISTANT => {
            db.count_sessions_without_own_prompt(CharacterPresence::WithoutCharacter)
        }
        _ => Ok(0),
    }
}

pub(super) fn insert(db: &Database, prompt: &SystemPromptFile) -> Result<StoredItem, DbError> {
    slug_key::insert(KIND, &prompt.name, |key| {
        db.insert_prompt(key, prompt, false)
    })
}

pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    prompt: &SystemPromptFile,
) -> Result<(), DbError> {
    db.update_prompt(stored.key(), prompt)
}
