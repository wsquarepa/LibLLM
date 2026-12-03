//! Name lookup for the kinds still keyed by slug. Each kind's adapter turns a name into its key
//! through the kind's id type, and each kind's UUID migration (ADR-0018) moves its own adapter
//! off this module, so the migration touches only that adapter.

use std::path::Path;

use super::{ImportError, ImportKind, StoredItem};

/// Rejects `name` when `key`, the key it resolves to, is empty, since such a name has no key to
/// store it under.
pub(super) fn validate_key(
    path: &Path,
    kind: ImportKind,
    name: &str,
    key: &str,
) -> Result<(), ImportError> {
    if key.is_empty() {
        return Err(ImportError::NameWithoutKey {
            path: path.to_owned(),
            kind,
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// The stored item, among `(key, name)` pairs, whose key is `key`. A slug matches names
/// case-insensitively and also names differing only in punctuation or spacing.
pub(super) fn find(
    kind: ImportKind,
    stored: impl IntoIterator<Item = (String, String)>,
    key: &str,
) -> Option<StoredItem> {
    stored
        .into_iter()
        .find(|(stored_key, _)| stored_key == key)
        .map(|(key, name)| StoredItem { kind, key, name })
}
