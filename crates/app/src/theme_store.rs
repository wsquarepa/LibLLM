//! Custom themes: the files in the data directory's `themes/` folder (ADR-0025).
//!
//! Each file is a toolkit theme set whose `themes` array holds one theme. The store reads a
//! theme's name, mode and raw JSON object; it knows nothing about the toolkit's colour grammar,
//! which the desktop app checks when it builds the theme.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use adamantine_core::character::slugify;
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
    theme_name_key(a) == theme_name_key(b)
}

/// The key a theme name is compared under: two names with one key name the same theme.
pub fn theme_name_key(name: &str) -> String {
    name.to_lowercase()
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
#[derive(Clone, Debug)]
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
        let checked: Vec<CheckedFile> = self
            .theme_paths()?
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

    /// The `.json` files of the themes folder, ordered by path. A folder that does not exist
    /// holds none. Errors when the folder exists and cannot be listed.
    fn theme_paths(&self) -> Result<Vec<PathBuf>, ThemeStoreError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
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
        Ok(paths)
    }

    fn error(&self, source: io::Error) -> ThemeStoreError {
        ThemeStoreError {
            path: self.dir.clone(),
            source,
        }
    }

    /// The names of the built-in themes, which no custom theme may take.
    pub fn built_in_names(&self) -> &[String] {
        &self.built_ins
    }

    /// The name of every theme file whose name can be read, whatever other fault it has, each
    /// with its file, ordered by path. Errors as [`Self::list`] does.
    fn named_files(&self) -> Result<Vec<(String, PathBuf)>, ThemeStoreError> {
        Ok(self
            .theme_paths()?
            .into_iter()
            .filter_map(|path| {
                let file = check_file(path, &self.built_ins);
                Some((file.name.clone()?, file.path().to_owned()))
            })
            .collect())
    }

    /// The names the themes folder takes: that of every theme file whose name can be read,
    /// whatever other fault it has, since a new theme of that name would clash with it. Errors
    /// as [`Self::list`] does.
    pub fn names(&self) -> Result<Vec<String>, ThemeStoreError> {
        Ok(self
            .named_files()?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    /// Writes `theme` as a new custom theme called `name`, in a theme set file of its own named
    /// with a slug of `name`, and returns the file's path. The file is written whole under a
    /// temporary name first, and never takes the place of an existing file.
    ///
    /// Errors with [`ThemeWriteError::NameTaken`] when a theme file or a built-in already has the
    /// name, ignoring case, with [`ThemeWriteError::Invalid`] when the theme fails the store's
    /// checks, and otherwise when the folder cannot be listed or the file cannot be written.
    pub fn insert(
        &self,
        name: &str,
        theme: Map<String, Value>,
    ) -> Result<PathBuf, ThemeWriteError> {
        let taken = self
            .names()?
            .into_iter()
            .chain(self.built_ins.iter().cloned())
            .any(|taken| same_theme_name(&taken, name));
        if taken {
            return Err(ThemeWriteError::NameTaken {
                name: name.to_owned(),
            });
        }
        let slug = theme_file_slug(name);
        let first_path = self.dir.join(theme_file_name(&slug, 1));
        let contents = theme_set_json(named_theme(first_path, name, theme, &self.built_ins)?);
        fs::create_dir_all(&self.dir).map_err(|source| self.write_error(&self.dir, source))?;
        let mut number = 1;
        loop {
            let path = self.dir.join(theme_file_name(&slug, number));
            match self.staged(&contents)?.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => number += 1,
                Err(error) => return Err(self.write_error(&path, error.error)),
            }
        }
    }

    /// Overwrites the file of the custom theme called `name`, ignoring case, with `theme`. The
    /// theme keeps the stored name and its file, so every reference to it still finds it. The
    /// file is replaced whole, by renaming a file written beside it.
    ///
    /// Errors with [`ThemeWriteError::Missing`] when no theme file has the name, with
    /// [`ThemeWriteError::Invalid`] when the theme fails the store's checks, and otherwise when
    /// the folder cannot be listed or the file cannot be written.
    pub fn replace(
        &self,
        name: &str,
        theme: Map<String, Value>,
    ) -> Result<PathBuf, ThemeWriteError> {
        let (stored_name, path) = self
            .named_files()?
            .into_iter()
            .find(|(stored, _)| same_theme_name(stored, name))
            .ok_or_else(|| ThemeWriteError::Missing {
                name: name.to_owned(),
            })?;
        let contents = theme_set_json(named_theme(
            path.clone(),
            &stored_name,
            theme,
            &self.built_ins,
        )?);
        self.staged(&contents)?
            .persist(&path)
            .map_err(|error| self.write_error(&path, error.error))?;
        Ok(path)
    }

    /// A temporary file in the themes folder holding `contents`, whose name the folder listing
    /// skips. Its contents reach the disk before it is returned, so renaming it over a theme file
    /// never leaves that file empty or partial after a crash; no backup covers themes.
    fn staged(&self, contents: &[u8]) -> Result<tempfile::NamedTempFile, ThemeWriteError> {
        let mut staged = tempfile::Builder::new()
            .prefix(".theme-")
            .suffix(".tmp")
            .tempfile_in(&self.dir)
            .map_err(|source| self.write_error(&self.dir, source))?;
        staged
            .write_all(contents)
            .and_then(|()| staged.as_file().sync_all())
            .map_err(|source| self.write_error(staged.path(), source))?;
        Ok(staged)
    }

    fn write_error(&self, path: &Path, source: io::Error) -> ThemeWriteError {
        ThemeWriteError::Write {
            path: path.to_owned(),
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

/// Why a theme could not be written to the themes folder.
#[derive(Debug, thiserror::Error)]
pub enum ThemeWriteError {
    #[error(transparent)]
    Invalid(#[from] ThemeFileError),
    #[error("a theme named {name:?} already exists")]
    NameTaken { name: String },
    #[error("there is no theme named {name:?} to replace")]
    Missing { name: String },
    #[error(transparent)]
    List(#[from] ThemeStoreError),
    #[error("cannot write the theme file {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// `theme`, a theme object read from the file at `path` to be imported, once it passes the
/// checks a file of the themes folder passes on its own: a non-empty name, a light or dark mode
/// and known app colours. A name a built-in or stored theme has is a collision for the import to
/// resolve, not a fault. Errors with the [`ThemeFileError`] naming the key and value at fault.
pub fn check_import(
    path: &Path,
    theme: &Map<String, Value>,
) -> Result<StoredTheme, ThemeFileError> {
    match theme.get(NAME_KEY) {
        Some(Value::String(name)) if !name.trim().is_empty() => {
            check_theme(path.to_owned(), name.clone(), theme.clone(), &[])
        }
        value => Err(ThemeFileError::Name {
            path: path.to_owned(),
            value: value.cloned(),
        }),
    }
}

/// The theme object `theme` called `name`, to be written to `path`, once it passes the checks a
/// file of the folder passes on its own beside the built-in themes named `built_ins`.
fn named_theme(
    path: PathBuf,
    name: &str,
    mut theme: Map<String, Value>,
    built_ins: &[String],
) -> Result<StoredTheme, ThemeFileError> {
    let value = Value::String(name.to_owned());
    if name.trim().is_empty() {
        return Err(ThemeFileError::Name {
            path,
            value: Some(value),
        });
    }
    theme.insert(NAME_KEY.to_owned(), value);
    check_theme(path, name.to_owned(), theme, built_ins)
}

/// The theme set file that holds `theme` alone, named after it, pretty-printed for hand editing.
#[expect(
    clippy::expect_used,
    reason = "a JSON value always serializes, since its object keys are strings"
)]
fn theme_set_json(theme: StoredTheme) -> Vec<u8> {
    let mut set = Map::new();
    set.insert(NAME_KEY.to_owned(), Value::String(theme.name));
    set.insert(
        THEMES_KEY.to_owned(),
        Value::Array(vec![Value::Object(theme.theme)]),
    );
    let mut contents =
        serde_json::to_vec_pretty(&Value::Object(set)).expect("a JSON value serializes");
    contents.push(b'\n');
    contents
}

/// The slug the file of a theme called `name` is named with: its ASCII letters and digits in
/// lowercase, runs of anything else as one hyphen, or "theme" when that leaves nothing. The file
/// name is never used to find a theme.
fn theme_file_slug(name: &str) -> String {
    match slugify(name) {
        slug if slug.is_empty() => "theme".to_owned(),
        slug => slug,
    }
}

/// The `number`th file name a theme file named with `slug` tries: the slug, then the slug with
/// "-2", "-3" and so on, so a new file never takes an existing one's place.
fn theme_file_name(slug: &str, number: u64) -> String {
    match number {
        1 => format!("{slug}.{THEME_FILE_EXTENSION}"),
        number => format!("{slug}-{number}.{THEME_FILE_EXTENSION}"),
    }
}
