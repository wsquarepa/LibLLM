//! Name lookup and key assignment for the kinds still keyed by slug. Each kind's UUID migration
//! (ADR-0018) moves its own adapter off this module, so the migration touches only that adapter.

use std::path::Path;

use adamantine_core::character::slugify;
use adamantine_storage::DbError;

use super::{ImportError, ImportKind, StoredItem};

/// Rejects a name whose slug is empty, since such a name has no key to store it under.
pub(super) fn validate_name(path: &Path, kind: ImportKind, name: &str) -> Result<(), ImportError> {
    if key(name).is_empty() {
        return Err(ImportError::NameWithoutKey {
            path: path.to_owned(),
            kind,
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// The key a name is stored and compared under: its slug, so names differing only in case,
/// punctuation or spacing share one.
pub(super) fn key(name: &str) -> String {
    slugify(name)
}

/// The stored item, among `(key, name)` pairs, whose key is the slug of `name`. This matches
/// case-insensitively and also matches names differing only in punctuation or spacing.
pub(super) fn find(
    kind: ImportKind,
    stored: Vec<(String, String)>,
    name: &str,
) -> Option<StoredItem> {
    let key = key(name);
    stored
        .into_iter()
        .find(|(stored_key, _)| *stored_key == key)
        .map(|(key, name)| StoredItem { kind, key, name })
}

/// Stores an item named `name` under its slug through `store`.
pub(super) fn insert(
    kind: ImportKind,
    name: &str,
    store: impl FnOnce(&str) -> Result<(), DbError>,
) -> Result<StoredItem, DbError> {
    let key = key(name);
    store(&key)?;
    Ok(StoredItem {
        kind,
        key,
        name: name.to_owned(),
    })
}
