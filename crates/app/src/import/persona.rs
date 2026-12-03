//! The Persona adapter: a text file whose stem names the persona.

use std::collections::HashSet;

use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use uuid::Uuid;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem};

const KIND: ImportKind = ImportKind::Persona;

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    Ok(ImportItem::Persona(PersonaFile {
        name: file.name_from_stem()?,
        persona: file.text()?.to_owned(),
    }))
}

/// Names equal ignoring case and surrounding whitespace collide, as storage compares them.
pub(super) fn name_key(name: &str) -> String {
    folded_name(name)
}

/// The persona this adapter stored `stored` under.
#[expect(
    clippy::expect_used,
    reason = "this adapter makes every persona's key from its UUID"
)]
fn persona_id(stored: &StoredItem) -> PersonaId {
    PersonaId::from_uuid(Uuid::parse_str(stored.key()).expect("a persona is keyed by its UUID"))
}

fn stored_item(id: &PersonaId, name: String) -> StoredItem {
    StoredItem {
        kind: KIND,
        key: id.to_string(),
        name,
    }
}

/// The persona whose name equals `name` case-insensitively.
pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(db
        .find_persona(name)?
        .map(|(id, name)| stored_item(&id, name)))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_personas()?
        .into_iter()
        .map(|(_, name)| folded_name(&name))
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
    db.count_sessions_with_persona(&persona_id(stored))
}

/// Stores the persona under a new UUIDv4.
pub(super) fn insert(db: &Database, persona: &PersonaFile) -> Result<StoredItem, DbError> {
    let id = db.insert_persona(persona)?;
    Ok(stored_item(&id, persona.name.trim().to_owned()))
}

/// Overwrites every field in place, keeping the UUID. A persona file carries no picture, so a stored one is cleared.
pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    persona: &PersonaFile,
) -> Result<(), DbError> {
    db.replace_persona(&persona_id(stored), persona)
}
