//! The Theme adapter: a toolkit theme set, one item per theme in its `themes` array (ADR-0025).
//! Only the desktop app offers it, since themes have no `admc` surface. A theme is stored by the
//! theme store as a file of its own in the themes folder, never in the database.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::{FileContent, ImportError, ImportItem};
use crate::theme_store::{ThemeStore, ThemeStoreError, ThemeWriteError, theme_name_key};

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

const THEMES_KEY: &str = "themes";
const NAME_KEY: &str = "name";
const MODE_KEY: &str = "mode";

/// A JSON object with a `themes` array.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .is_some_and(|object| object.get(THEMES_KEY).is_some_and(Value::is_array))
}

/// One item per entry of the set's `themes` array, in file order, each the entry as the set
/// holds it. An entry that is not a theme object is an item all the same, which the theme's own
/// check refuses ([`crate::theme_store::check_import`]), so it never stops the other themes of
/// its set.
///
/// Errors when the file is not UTF-8 or not JSON, with [`ImportError::NotThemeSet`] when it is
/// not an object with a `themes` array, and with [`ImportError::EmptyThemeSet`] when that array
/// is empty.
pub(super) fn parse(file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
    let set: Value =
        serde_json::from_str(file.text()?).map_err(|source| ImportError::InvalidJson {
            path: file.path.to_owned(),
            source: source.into(),
        })?;
    let Some(Value::Array(themes)) = set.get(THEMES_KEY) else {
        return Err(ImportError::NotThemeSet {
            path: file.path.to_owned(),
        });
    };
    if themes.is_empty() {
        return Err(ImportError::EmptyThemeSet {
            path: file.path.to_owned(),
        });
    }
    Ok(themes.iter().cloned().map(ImportItem::Theme).collect())
}

/// The theme's `name`, or an empty name when it has no name string or is no theme object, which
/// the theme's own check refuses.
pub(super) fn name(theme: &Value) -> &str {
    theme
        .get(NAME_KEY)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Gives the theme the name `name`. An entry that is no theme object has no name to set, and is
/// never stored.
pub(super) fn set_name(theme: &mut Value, name: String) {
    if let Value::Object(theme) = theme {
        theme.insert(NAME_KEY.to_owned(), Value::String(name));
    }
}

/// "Theme · Light" or "Theme · Dark" after the theme's mode, or "Theme" when its mode is neither.
pub(super) fn preview(theme: &Value) -> String {
    match theme.get(MODE_KEY).and_then(Value::as_str) {
        Some("light") => "Theme · Light".to_owned(),
        Some("dark") => "Theme · Dark".to_owned(),
        _ => "Theme".to_owned(),
    }
}

pub(super) fn name_key(name: &str) -> String {
    theme_name_key(name)
}

/// The comparison keys of the names the themes folder takes. Errors when the folder exists and
/// cannot be listed.
pub(super) fn stored_keys(store: &ThemeStore) -> Result<HashSet<String>, ThemeStoreError> {
    Ok(store.names()?.iter().map(|name| name_key(name)).collect())
}

/// The comparison keys of the built-in themes' names, which an import never replaces.
pub(super) fn built_in_keys(store: &ThemeStore) -> HashSet<String> {
    store
        .built_in_names()
        .iter()
        .map(|name| name_key(name))
        .collect()
}

/// Writes the theme as a new file of the themes folder. Errors with
/// [`ThemeWriteError::NotThemeObject`] when it is no theme object.
pub(super) fn insert(store: &ThemeStore, theme: &Value) -> Result<(), ThemeWriteError> {
    store.insert(name(theme), object(theme)?).map(drop)
}

/// Overwrites the file of the stored theme the theme's name finds, keeping the stored name.
/// Errors with [`ThemeWriteError::NotThemeObject`] when it is no theme object.
pub(super) fn replace(store: &ThemeStore, theme: &Value) -> Result<(), ThemeWriteError> {
    store.replace(name(theme), object(theme)?).map(drop)
}

fn object(theme: &Value) -> Result<Map<String, Value>, ThemeWriteError> {
    match theme {
        Value::Object(theme) => Ok(theme.clone()),
        value => Err(ThemeWriteError::NotThemeObject {
            value: value.clone(),
        }),
    }
}
