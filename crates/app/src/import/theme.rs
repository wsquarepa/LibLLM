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

/// One item per theme of the set, in file order, each the theme's object as the set holds it.
///
/// Errors when the file is not UTF-8 or not JSON, with [`ImportError::NotThemeSet`] when it is
/// not an object whose `themes` array holds only objects, and with
/// [`ImportError::EmptyThemeSet`] when that array is empty.
pub(super) fn parse(file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
    let set: Value =
        serde_json::from_str(file.text()?).map_err(|source| ImportError::InvalidJson {
            path: file.path.to_owned(),
            source: source.into(),
        })?;
    let not_theme_set = || ImportError::NotThemeSet {
        path: file.path.to_owned(),
    };
    let Some(Value::Array(themes)) = set.get(THEMES_KEY) else {
        return Err(not_theme_set());
    };
    if themes.is_empty() {
        return Err(ImportError::EmptyThemeSet {
            path: file.path.to_owned(),
        });
    }
    themes
        .iter()
        .map(|theme| match theme {
            Value::Object(theme) => Ok(ImportItem::Theme(theme.clone())),
            _ => Err(not_theme_set()),
        })
        .collect()
}

/// The theme's `name`, or an empty name when it has no name string, which the theme's own check
/// refuses.
pub(super) fn name(theme: &Map<String, Value>) -> &str {
    theme
        .get(NAME_KEY)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(super) fn set_name(theme: &mut Map<String, Value>, name: String) {
    theme.insert(NAME_KEY.to_owned(), Value::String(name));
}

/// "Theme · Light" or "Theme · Dark" after the theme's mode, or "Theme" when its mode is neither.
pub(super) fn preview(theme: &Map<String, Value>) -> String {
    match theme.get(MODE_KEY).and_then(Value::as_str) {
        Some("light") => "Theme · Light".to_owned(),
        Some("dark") => "Theme · Dark".to_owned(),
        _ => "Theme".to_owned(),
    }
}

pub(super) fn name_key(name: &str) -> String {
    theme_name_key(name)
}

/// The comparison keys of the names the themes folder takes, then those of the built-in themes,
/// which an import never replaces.
pub(super) fn keys(
    store: &ThemeStore,
) -> Result<(HashSet<String>, HashSet<String>), ThemeStoreError> {
    let stored = store.names()?.iter().map(|name| name_key(name)).collect();
    let built_in = store
        .built_in_names()
        .iter()
        .map(|name| name_key(name))
        .collect();
    Ok((stored, built_in))
}

/// Writes the theme as a new file of the themes folder.
pub(super) fn insert(
    store: &ThemeStore,
    theme: &Map<String, Value>,
) -> Result<(), ThemeWriteError> {
    store.insert(name(theme), theme.clone()).map(drop)
}

/// Overwrites the file of the stored theme the theme's name finds, keeping the stored name.
pub(super) fn replace(
    store: &ThemeStore,
    theme: &Map<String, Value>,
) -> Result<(), ThemeWriteError> {
    store.replace(name(theme), theme.clone()).map(drop)
}
