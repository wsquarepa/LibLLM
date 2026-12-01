//! The Persona adapter: a text file whose stem names the persona.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::persona::PersonaFile;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, slug_key};

const KIND: ImportKind = ImportKind::Persona;

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    Ok(ImportItem::Persona(PersonaFile {
        name: file.name_from_stem()?,
        persona: file.text()?.to_owned(),
    }))
}

pub(super) fn validate_name(path: &Path, name: &str) -> Result<(), ImportError> {
    slug_key::validate_name(path, KIND, name)
}

pub(super) fn name_key(name: &str) -> String {
    slug_key::key(name)
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(slug_key::find(KIND, db.list_personas()?, name))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_personas()?
        .into_iter()
        .map(|(key, _)| key)
        .collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_personas()?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    db.count_sessions_with_persona(stored.key())
}

pub(super) fn insert(db: &Database, persona: &PersonaFile) -> Result<StoredItem, DbError> {
    slug_key::insert(KIND, &persona.name, |key| db.insert_persona(key, persona))
}

/// Overwrites every field. A persona file carries no picture, so a stored one is cleared.
pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    persona: &PersonaFile,
) -> Result<(), DbError> {
    db.replace_persona(stored.key(), persona)
}
