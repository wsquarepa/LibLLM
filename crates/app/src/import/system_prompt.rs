//! The System prompt adapter: a text file whose stem names the prompt.

use adamantine_core::system_prompt::SystemPromptFile;

use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem};

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    Ok(ImportItem::SystemPrompt(SystemPromptFile {
        name: file.name_from_stem()?,
        content: file.text()?.to_owned(),
    }))
}

pub(super) fn stored(db: &Database) -> Result<Vec<(String, String)>, DbError> {
    Ok(db
        .list_prompts()?
        .into_iter()
        .map(|entry| (entry.slug, entry.name))
        .collect())
}

pub(super) fn insert(db: &Database, key: &str, prompt: &SystemPromptFile) -> Result<(), DbError> {
    db.insert_prompt(key, prompt, false)
}

pub(super) fn replace(db: &Database, key: &str, prompt: &SystemPromptFile) -> Result<(), DbError> {
    db.update_prompt(key, prompt)
}
