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
const COLORS_KEY: &str = "colors";
/// The prefix of the colours the app reads from a theme's raw JSON, because the toolkit's colour
/// struct drops keys it does not know.
const APP_COLOUR_PREFIX: &str = "adamantine.";
/// Every app colour a theme may set under `colors`, each landing with the feature that reads it.
/// Until one does, every key with [`APP_COLOUR_PREFIX`] is unknown and makes its theme invalid.
const APP_COLOURS: &[&str] = &[];

/// Whether a theme is for light or for dark mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

/// One custom theme as its file holds it, with a valid name and mode.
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
    fn is_named(&self, name: &str) -> bool {
        same_theme_name(&self.name, name)
    }
}

/// Whether `a` and `b` name the same theme. Theme names are unique case-insensitively.
pub fn same_theme_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Why a theme file is not a valid theme. Each names the file, and the key and value at fault
/// where there is one.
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
    #[error("the theme file {path} has no `{THEMES_KEY}` list of theme objects")]
    NotThemeSet { path: PathBuf },
    #[error("the theme file {path} holds {count} themes in `{THEMES_KEY}`, not exactly one")]
    ThemeCount { path: PathBuf, count: usize },
    #[error("the theme in {path} has `{NAME_KEY}` {}, not a non-empty string", shown(.value.as_ref()))]
    Name { path: PathBuf, value: Option<Value> },
    #[error("the theme in {path} has `{NAME_KEY}` {name:?}, the name of a built-in theme")]
    BuiltInName { path: PathBuf, name: String },
    #[error("the theme in {path} has `{NAME_KEY}` {name:?}, as does the theme in {with}")]
    NameClash {
        path: PathBuf,
        name: String,
        with: PathBuf,
    },
    #[error("the theme in {path} has `{MODE_KEY}` {}, not \"light\" or \"dark\"", shown(.value.as_ref()))]
    Mode { path: PathBuf, value: Option<Value> },
    #[error("the theme in {path} sets the unknown app colour `{key}` to {value}")]
    UnknownAppColour {
        path: PathBuf,
        key: String,
        value: Value,
    },
}

impl ThemeFileError {
    /// The theme file at fault.
    pub fn path(&self) -> &Path {
        match self {
            Self::Read { path, .. }
            | Self::Json { path, .. }
            | Self::NotThemeSet { path }
            | Self::ThemeCount { path, .. }
            | Self::Name { path, .. }
            | Self::BuiltInName { path, .. }
            | Self::NameClash { path, .. }
            | Self::Mode { path, .. }
            | Self::UnknownAppColour { path, .. } => path,
        }
    }
}

/// A key's value as an error message shows it: its JSON, or "nothing" when the key is absent.
fn shown(value: Option<&Value>) -> String {
    value.map_or_else(|| "nothing".to_owned(), Value::to_string)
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
    /// The valid themes, ordered by name ignoring case.
    pub themes: Vec<StoredTheme>,
    /// The files that are not valid themes, ordered by path.
    pub invalid: Vec<ThemeFileError>,
}

/// The custom themes of one data directory.
#[derive(Debug)]
pub struct ThemeStore {
    dir: PathBuf,
    /// The names of the built-in themes, which no custom theme may take.
    built_ins: Vec<String>,
}

impl ThemeStore {
    /// The store of the data directory at `data_dir`, beside the built-in themes named
    /// `built_ins`.
    pub fn new(data_dir: &Path, built_ins: &[&str]) -> Self {
        Self {
            dir: data_dir.join(THEMES_DIR),
            built_ins: built_ins.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    /// Reads and checks every `.json` file in the themes folder. A folder that does not exist
    /// holds no themes. Returns an error only when the folder exists and cannot be listed; a file
    /// that is not a valid theme is listed in [`ThemeListing::invalid`] instead, without stopping
    /// the others. Each file is checked on its own first; then every theme that passes and
    /// shares its name, ignoring case, with another that passes is invalid.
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
        let mut read = Vec::new();
        let mut invalid = Vec::new();
        for path in paths {
            match read_theme(path, &self.built_ins) {
                Ok(theme) => read.push(theme),
                Err(error) => invalid.push(error),
            }
        }
        let (mut themes, clashes) = without_clashes(read);
        invalid.extend(clashes);
        invalid.sort_by(|a, b| a.path().cmp(b.path()));
        themes.sort_by_cached_key(|theme| theme.name.to_lowercase());
        Ok(ThemeListing { themes, invalid })
    }

    fn error(&self, source: io::Error) -> ThemeStoreError {
        ThemeStoreError {
            path: self.dir.clone(),
            source,
        }
    }
}

/// The theme in the file at `path`, checked on its own: beside nothing but the built-in themes
/// named `built_ins`.
fn read_theme(path: PathBuf, built_ins: &[String]) -> Result<StoredTheme, ThemeFileError> {
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(source) => return Err(ThemeFileError::Read { path, source }),
    };
    let set: Value = match serde_json::from_str(&text) {
        Ok(set) => set,
        Err(source) => return Err(ThemeFileError::Json { path, source }),
    };
    let theme = match only_theme(set) {
        Ok(theme) => theme,
        Err(OnlyTheme::NotThemeSet) => return Err(ThemeFileError::NotThemeSet { path }),
        Err(OnlyTheme::Count(count)) => return Err(ThemeFileError::ThemeCount { path, count }),
    };
    let name = match theme.get(NAME_KEY) {
        Some(Value::String(name)) if !name.trim().is_empty() => name.clone(),
        value => {
            let value = value.cloned();
            return Err(ThemeFileError::Name { path, value });
        }
    };
    if built_ins
        .iter()
        .any(|built_in| same_theme_name(built_in, &name))
    {
        return Err(ThemeFileError::BuiltInName { path, name });
    }
    let mode = match theme.get(MODE_KEY) {
        Some(Value::String(mode)) if mode == "light" => Mode::Light,
        Some(Value::String(mode)) if mode == "dark" => Mode::Dark,
        value => {
            let value = value.cloned();
            return Err(ThemeFileError::Mode { path, value });
        }
    };
    if let Some((key, value)) = unknown_app_colour(&theme) {
        let (key, value) = (key.clone(), value.clone());
        return Err(ThemeFileError::UnknownAppColour { path, key, value });
    }
    Ok(StoredTheme {
        name,
        mode,
        path,
        theme,
    })
}

/// The first key of `theme`'s colours that has [`APP_COLOUR_PREFIX`] but is no app colour, with
/// its value.
fn unknown_app_colour(theme: &Map<String, Value>) -> Option<(&String, &Value)> {
    theme
        .get(COLORS_KEY)
        .and_then(Value::as_object)?
        .iter()
        .find(|(key, _)| key.starts_with(APP_COLOUR_PREFIX) && !APP_COLOURS.contains(&key.as_str()))
}

/// Splits `themes` into those whose name no other theme in `themes` shares, ignoring case, and
/// the errors of those that share one.
fn without_clashes(themes: Vec<StoredTheme>) -> (Vec<StoredTheme>, Vec<ThemeFileError>) {
    let names: Vec<(String, PathBuf)> = themes
        .iter()
        .map(|theme| (theme.name.clone(), theme.path.clone()))
        .collect();
    let mut unique = Vec::new();
    let mut clashes = Vec::new();
    for theme in themes {
        let other = names
            .iter()
            .find(|(name, path)| theme.is_named(name) && *path != theme.path);
        match other {
            Some((_, with)) => clashes.push(ThemeFileError::NameClash {
                path: theme.path,
                name: theme.name,
                with: with.clone(),
            }),
            None => unique.push(theme),
        }
    }
    (unique, clashes)
}

/// Why a theme set does not hold exactly one theme.
enum OnlyTheme {
    /// It has no `themes` array, or its one entry is not an object.
    NotThemeSet,
    /// Its `themes` array holds this many entries, not one.
    Count(usize),
}

/// The one theme of the theme set `set`.
fn only_theme(mut set: Value) -> Result<Map<String, Value>, OnlyTheme> {
    let Some(Value::Array(themes)) = set.get_mut(THEMES_KEY).map(Value::take) else {
        return Err(OnlyTheme::NotThemeSet);
    };
    match <[Value; 1]>::try_from(themes) {
        Ok([Value::Object(theme)]) => Ok(theme),
        Ok(_) => Err(OnlyTheme::NotThemeSet),
        Err(themes) => Err(OnlyTheme::Count(themes.len())),
    }
}
