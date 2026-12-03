//! The Persona adapter: a text file whose stem names the persona.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::persona::{PersonaFile, PersonaId};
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
    slug_key::validate_key(path, KIND, name, &name_key(name))
}

/// The key a name is stored and compared under: the slug of the persona it names, so names
/// differing only in case, punctuation or spacing share one.
pub(super) fn name_key(name: &str) -> String {
    PersonaId::from_name(name).into_slug()
}

/// The persona stored under `stored`'s key.
fn persona_id(stored: &StoredItem) -> PersonaId {
    PersonaId::from_slug(stored.key())
}

fn stored_keys(db: &Database) -> Result<Vec<(String, String)>, DbError> {
    Ok(db
        .list_personas()?
        .into_iter()
        .map(|(id, name)| (id.into_slug(), name))
        .collect())
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(slug_key::find(KIND, stored_keys(db)?, &name_key(name)))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(stored_keys(db)?.into_iter().map(|(key, _)| key).collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_personas()?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    db.count_sessions_with_persona(&persona_id(stored))
}

pub(super) fn insert(db: &Database, persona: &PersonaFile) -> Result<StoredItem, DbError> {
    let id = PersonaId::from_name(&persona.name);
    db.insert_persona(&id, persona)?;
    Ok(StoredItem {
        kind: KIND,
        key: id.into_slug(),
        name: persona.name.clone(),
    })
}

/// Overwrites every field. A persona file carries no picture, so a stored one is cleared.
pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    persona: &PersonaFile,
) -> Result<(), DbError> {
    db.replace_persona(&persona_id(stored), persona)
}
