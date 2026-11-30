//! The Persona adapter: a text file whose stem names the persona.

use adamantine_core::persona::PersonaFile;

use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem};

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    Ok(ImportItem::Persona(PersonaFile {
        name: file.name_from_stem()?,
        persona: file.text()?.to_owned(),
    }))
}

pub(super) fn stored(db: &Database) -> Result<Vec<(String, String)>, DbError> {
    db.list_personas()
}

pub(super) fn insert(db: &Database, key: &str, persona: &PersonaFile) -> Result<(), DbError> {
    db.insert_persona(key, persona)
}

/// Overwrites the name and text. A persona file carries no picture, so a stored one is kept.
pub(super) fn replace(db: &Database, key: &str, persona: &PersonaFile) -> Result<(), DbError> {
    db.update_persona(key, persona)
}
