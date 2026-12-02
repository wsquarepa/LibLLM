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
    #[error("cannot read `JSON` from the theme file {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the theme file {path} has invalid `JSON` near {value:?}")]
    Json {
        path: PathBuf,
        value: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("the theme file {path} has `{THEMES_KEY}` {}, expected one theme object in an array", shown(.value.as_ref()))]
    NotThemeSet { path: PathBuf, value: Option<Value> },
    #[error("the theme file {path} holds {count} themes in `{THEMES_KEY}`, not exactly one")]
    ThemeCount { path: PathBuf, count: usize },
    #[error("the theme in {path} has `{NAME_KEY}` {}, not a non-empty string", shown(.value.as_ref()))]
    Name { path: PathBuf, value: Option<Value> },
    #[error("the theme in {} has `{NAME_KEY}` {:?}, the name of a built-in theme", .theme.path.display(), .theme.name)]
    BuiltInName { theme: Box<StoredTheme> },
    #[error("the theme in {} has `{NAME_KEY}` {:?}, as does the theme in {with}", .theme.path.display(), .theme.name)]
    NameClash {
        theme: Box<StoredTheme>,
        with: PathBuf,
    },
    #[error("the theme in {path} has `{MODE_KEY}` {}, not \"light\" or \"dark\"", shown(.value.as_ref()))]
    Mode {
        path: PathBuf,
        name: String,
        value: Option<Value>,
    },
    #[error("the theme in {path} sets the unknown app colour `{key}` to {value}")]
    UnknownAppColour {
        path: PathBuf,
        name: String,
        key: String,
        value: Box<Value>,
    },
}

impl ThemeFileError {
    /// The theme file at fault.
    pub fn path(&self) -> &Path {
        match self {
            Self::Read { path, .. }
            | Self::Json { path, .. }
            | Self::NotThemeSet { path, .. }
            | Self::ThemeCount { path, .. }
            | Self::Name { path, .. }
            | Self::Mode { path, .. }
            | Self::UnknownAppColour { path, .. } => path,
            Self::BuiltInName { theme } | Self::NameClash { theme, .. } => &theme.path,
        }
    }

    /// The name declared by the file, when its single theme has a valid name.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Mode { name, .. } | Self::UnknownAppColour { name, .. } => Some(name),
            Self::BuiltInName { theme } | Self::NameClash { theme, .. } => Some(&theme.name),
            _ => None,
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

/// Why a file could not be deleted from the themes folder.
#[derive(Debug, thiserror::Error)]
pub enum DeleteThemeError {
    #[error("{path} is not a JSON file in the themes folder {folder}")]
    OutsideStore { path: PathBuf, folder: PathBuf },
    #[error("cannot delete the theme file {path}")]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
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
    /// the others. Every file whose name can be read takes part in the clash check, whatever
    /// other fault it has: a theme that passes its own checks but shares its name, ignoring case,
    /// with another such file is invalid by that clash. Each invalid file has one reason, its own
    /// fault before the clash.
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
            if has_theme_extension(&path) && path.is_file() {
                paths.push(path);
            }
        }
        paths.sort();
        let checked: Vec<CheckedFile> = paths
            .into_iter()
            .map(|path| check_file(path, &self.built_ins))
            .collect();
        let names: Vec<(String, PathBuf)> = checked
            .iter()
            .filter_map(|file| Some((file.name.clone()?, file.path().to_owned())))
            .collect();
        let mut listing = ThemeListing::default();
        for file in checked {
            match file.theme {
                Err(error) => listing.invalid.push(error),
                Ok(theme) => match namesake(&names, &theme) {
                    Some(with) => listing.invalid.push(ThemeFileError::NameClash {
                        with: with.to_owned(),
                        theme: Box::new(theme),
                    }),
                    None => listing.themes.push(theme),
                },
            }
        }
        listing
            .themes
            .sort_by_cached_key(|theme| theme.name.to_lowercase());
        Ok(listing)
    }

    /// Deletes a listed file, valid or invalid. Returns an error if `path` is outside this
    /// store or the filesystem refuses to remove it. A symlink is removed without following it.
    pub fn delete(&self, path: &Path) -> Result<(), DeleteThemeError> {
        if path.parent() != Some(&self.dir) || !has_theme_extension(path) {
            return Err(DeleteThemeError::OutsideStore {
                path: path.to_owned(),
                folder: self.dir.clone(),
            });
        }
        fs::remove_file(path).map_err(|source| DeleteThemeError::Remove {
            path: path.to_owned(),
            source,
        })
    }

    fn error(&self, source: io::Error) -> ThemeStoreError {
        ThemeStoreError {
            path: self.dir.clone(),
            source,
        }
    }
}

fn has_theme_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(THEME_FILE_EXTENSION))
}

/// One theme file after the checks it can pass on its own.
struct CheckedFile {
    /// The theme's name, whenever the file holds one, whatever other fault it has.
    name: Option<String>,
    theme: Result<StoredTheme, ThemeFileError>,
}

impl CheckedFile {
    fn path(&self) -> &Path {
        match &self.theme {
            Ok(theme) => &theme.path,
            Err(error) => error.path(),
        }
    }
}

/// The theme in the file at `path`, checked on its own: beside nothing but the built-in themes
/// named `built_ins`.
fn check_file(path: PathBuf, built_ins: &[String]) -> CheckedFile {
    let theme = match read_theme_object(path.clone()) {
        Ok(theme) => theme,
        Err(error) => {
            return CheckedFile {
                name: None,
                theme: Err(error),
            };
        }
    };
    let name = match theme.get(NAME_KEY) {
        Some(Value::String(name)) if !name.trim().is_empty() => name.clone(),
        value => {
            let value = value.cloned();
            return CheckedFile {
                name: None,
                theme: Err(ThemeFileError::Name { path, value }),
            };
        }
    };
    CheckedFile {
        name: Some(name.clone()),
        theme: check_theme(path, name, theme, built_ins),
    }
}

/// The one theme object of the theme set file at `path`.
fn read_theme_object(path: PathBuf) -> Result<Map<String, Value>, ThemeFileError> {
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(source) => return Err(ThemeFileError::Read { path, source }),
    };
    let set: Value = match serde_json::from_str(&text) {
        Ok(set) => set,
        Err(source) => {
            let line = text
                .lines()
                .nth(source.line().saturating_sub(1))
                .unwrap_or_default();
            const EXCERPT_LENGTH: usize = 120;
            let column = source.column().saturating_sub(1).min(line.len());
            let start = line.floor_char_boundary(column.saturating_sub(EXCERPT_LENGTH / 2));
            let end = line.ceil_char_boundary((start + EXCERPT_LENGTH).min(line.len()));
            let value = line[start..end].to_owned();
            return Err(ThemeFileError::Json {
                path,
                value,
                source,
            });
        }
    };
    match only_theme(set) {
        Ok(theme) => Ok(theme),
        Err(OnlyTheme::NotThemeSet(value)) => Err(ThemeFileError::NotThemeSet { path, value }),
        Err(OnlyTheme::Count(count)) => Err(ThemeFileError::ThemeCount { path, count }),
    }
}

/// The theme object `theme` called `name`, from the file at `path`, once its name is no built-in's,
/// its mode is light or dark and its app colours are known.
fn check_theme(
    path: PathBuf,
    name: String,
    theme: Map<String, Value>,
    built_ins: &[String],
) -> Result<StoredTheme, ThemeFileError> {
    let mode = match theme.get(MODE_KEY) {
        Some(Value::String(mode)) if mode == "light" => Mode::Light,
        Some(Value::String(mode)) if mode == "dark" => Mode::Dark,
        value => {
            let value = value.cloned();
            return Err(ThemeFileError::Mode { path, name, value });
        }
    };
    if let Some((key, value)) = unknown_app_colour(&theme) {
        let (key, value) = (key.clone(), value.clone());
        return Err(ThemeFileError::UnknownAppColour {
            path,
            name,
            key,
            value: Box::new(value),
        });
    }
    let theme = StoredTheme {
        name,
        mode,
        path,
        theme,
    };
    if built_ins.iter().any(|built_in| theme.is_named(built_in)) {
        return Err(ThemeFileError::BuiltInName {
            theme: Box::new(theme),
        });
    }
    Ok(theme)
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

/// The file of another theme in `names`, each a theme name and its file, that shares `theme`'s
/// name, ignoring case.
fn namesake<'a>(names: &'a [(String, PathBuf)], theme: &StoredTheme) -> Option<&'a Path> {
    names
        .iter()
        .find(|(name, path)| theme.is_named(name) && *path != theme.path)
        .map(|(_, path)| path.as_path())
}

/// Why a theme set does not hold exactly one theme.
enum OnlyTheme {
    /// It has no `themes` array, or its one entry is not an object.
    NotThemeSet(Option<Value>),
    /// Its `themes` array holds this many entries, not one.
    Count(usize),
}

/// The one theme of the theme set `set`.
fn only_theme(mut set: Value) -> Result<Map<String, Value>, OnlyTheme> {
    let themes = match set.get_mut(THEMES_KEY).map(Value::take) {
        Some(Value::Array(themes)) => themes,
        value => return Err(OnlyTheme::NotThemeSet(value)),
    };
    match <[Value; 1]>::try_from(themes) {
        Ok([Value::Object(theme)]) => Ok(theme),
        Ok([value]) => Err(OnlyTheme::NotThemeSet(Some(Value::Array(vec![value])))),
        Err(themes) => Err(OnlyTheme::Count(themes.len())),
    }
}
