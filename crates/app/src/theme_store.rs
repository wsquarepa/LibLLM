//! Custom themes: the files in the data directory's `themes/` folder (ADR-0025).
//!
//! Each file is a toolkit theme set whose `themes` array holds one theme. The store reads a
//! theme's name, mode and raw JSON object; it knows nothing about the toolkit's colour grammar,
//! which the desktop app checks when it builds the theme.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// The folder of custom themes inside a data directory.
const THEMES_DIR: &str = "themes";
const THEME_FILE_EXTENSION: &str = "json";
const THEMES_KEY: &str = "themes";
const NAME_KEY: &str = "name";
const MODE_KEY: &str = "mode";

/// Whether a theme is for light or for dark mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

/// One custom theme as its file holds it.
#[derive(Debug)]
pub struct StoredTheme {
    pub name: String,
    pub mode: Mode,
    pub path: PathBuf,
    /// The theme's entry in its file's `themes` array, unchanged.
    pub theme: Map<String, Value>,
}

impl StoredTheme {
    /// Whether this theme is the one called `name`. Names match case-insensitively.
    pub fn is_named(&self, name: &str) -> bool {
        same_theme_name(&self.name, name)
    }
}

/// Whether `a` and `b` name the same theme. Theme names are unique case-insensitively.
pub fn same_theme_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// A theme file that could not be read as a theme.
#[derive(Debug, thiserror::Error)]
pub enum ThemeFileError {
    #[error("cannot read the theme file {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the theme file {path} is not JSON")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("the theme file {path} is not a theme set holding exactly one theme")]
    NotOneTheme { path: PathBuf },
    #[error("the theme in {path} has no `{NAME_KEY}` string")]
    MissingName { path: PathBuf },
    #[error("the theme in {path} has no `{MODE_KEY}` of \"light\" or \"dark\"")]
    Mode { path: PathBuf },
}

/// The themes folder could not be listed.
#[derive(Debug, thiserror::Error)]
#[error("cannot list the themes folder {path}")]
pub struct ThemeStoreError {
    pub path: PathBuf,
    #[source]
    pub source: io::Error,
}

/// What the themes folder holds.
#[derive(Debug, Default)]
pub struct ThemeListing {
    /// The themes read, ordered by name ignoring case.
    pub themes: Vec<StoredTheme>,
    /// The files that are not themes, ordered by path.
    pub unreadable: Vec<ThemeFileError>,
}

/// The custom themes of one data directory.
#[derive(Debug)]
pub struct ThemeStore {
    dir: PathBuf,
}

impl ThemeStore {
    /// The store of the data directory at `data_dir`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(THEMES_DIR),
        }
    }

    /// Reads every `.json` file in the themes folder. A folder that does not exist holds no
    /// themes. Returns an error only when the folder exists and cannot be listed; a file that
    /// cannot be read as a theme is listed in [`ThemeListing::unreadable`] instead.
    pub fn list(&self) -> Result<ThemeListing, ThemeStoreError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(ThemeListing::default());
            }
            Err(source) => return Err(self.error(source)),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry.map_err(|source| self.error(source))?.path();
            let is_theme_file = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(THEME_FILE_EXTENSION));
            if is_theme_file && path.is_file() {
                paths.push(path);
            }
        }
        paths.sort();
        let mut listing = ThemeListing::default();
        for path in paths {
            match read_theme(path) {
                Ok(theme) => listing.themes.push(theme),
                Err(error) => listing.unreadable.push(error),
            }
        }
        listing
            .themes
            .sort_by_cached_key(|theme| theme.name.to_lowercase());
        Ok(listing)
    }

    fn error(&self, source: io::Error) -> ThemeStoreError {
        ThemeStoreError {
            path: self.dir.clone(),
            source,
        }
    }
}

fn read_theme(path: PathBuf) -> Result<StoredTheme, ThemeFileError> {
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(source) => return Err(ThemeFileError::Read { path, source }),
    };
    let set: Value = match serde_json::from_str(&text) {
        Ok(set) => set,
        Err(source) => return Err(ThemeFileError::Json { path, source }),
    };
    let theme = match only_theme(set) {
        Some(theme) => theme,
        None => return Err(ThemeFileError::NotOneTheme { path }),
    };
    let Some(name) = theme.get(NAME_KEY).and_then(Value::as_str) else {
        return Err(ThemeFileError::MissingName { path });
    };
    let mode = match theme.get(MODE_KEY).and_then(Value::as_str) {
        Some("light") => Mode::Light,
        Some("dark") => Mode::Dark,
        _ => return Err(ThemeFileError::Mode { path }),
    };
    Ok(StoredTheme {
        name: name.to_owned(),
        mode,
        path,
        theme,
    })
}

/// The one theme of the theme set `set`, or `None` when `set` is not a set holding exactly one.
fn only_theme(mut set: Value) -> Option<Map<String, Value>> {
    let Some(Value::Array(themes)) = set.get_mut(THEMES_KEY).map(Value::take) else {
        return None;
    };
    match <[Value; 1]>::try_from(themes) {
        Ok([Value::Object(theme)]) => Some(theme),
        _ => None,
    }
}
