//! Custom themes: the files in the data directory's `themes/` folder (ADR-0025).
//!
//! Each file is a toolkit theme set whose `themes` array holds one theme. The store reads a
//! theme's name, mode and raw JSON object; it knows nothing about the toolkit's colour grammar,
//! which the desktop app checks when it builds the theme.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use adamantine_core::character::slugify;
use adamantine_core::text::{error_chain, first_free_name};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use serde_json::{Map, Value};
use tokio::sync::mpsc::error::TrySendError;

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
/// The group chat speaker palette: a reply's speaker name takes the colour of the member's
/// position in the cast, the first member `adamantine.speaker.1`.
pub const SPEAKER_COLOURS: [&str; 8] = [
    "adamantine.speaker.1",
    "adamantine.speaker.2",
    "adamantine.speaker.3",
    "adamantine.speaker.4",
    "adamantine.speaker.5",
    "adamantine.speaker.6",
    "adamantine.speaker.7",
    "adamantine.speaker.8",
];
/// What the matched pieces of a message search hit's snippet are drawn on.
pub const SEARCH_HIT_COLOUR: &str = "adamantine.search_hit";
/// Every app colour a theme may set under `colors`, each landing with the feature that reads it.
/// Any other key beginning with `adamantine.` makes its theme invalid.
pub const APP_COLOURS: &[&str] = &[
    SPEAKER_COLOURS[0],
    SPEAKER_COLOURS[1],
    SPEAKER_COLOURS[2],
    SPEAKER_COLOURS[3],
    SPEAKER_COLOURS[4],
    SPEAKER_COLOURS[5],
    SPEAKER_COLOURS[6],
    SPEAKER_COLOURS[7],
    SEARCH_HIT_COLOUR,
];

/// Whether a theme is for light or for dark mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

impl Mode {
    /// The mode as a theme's `mode` key holds it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// What a save makes of a theme object: its name and mode, and each colour the editor changed.
/// Every other key of the object is left as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeEdit {
    pub name: String,
    pub mode: Mode,
    /// Each changed colour under `colors`, with its value exactly as typed, or `None` to remove
    /// the key so the colour is derived.
    pub colours: Vec<(String, Option<String>)>,
}

impl ThemeEdit {
    /// Writes this edit into `theme`: sets its name and mode, sets or removes each changed
    /// colour, and keeps every other key, and the order of the keys it keeps. A `colors` value
    /// that is not an object holds no colour the toolkit reads, so it is replaced by one when a
    /// colour is set or removed.
    pub fn apply(&self, theme: &mut Map<String, Value>) {
        theme.insert(NAME_KEY.to_owned(), Value::String(self.name.clone()));
        theme.insert(
            MODE_KEY.to_owned(),
            Value::String(self.mode.as_str().to_owned()),
        );
        if self.colours.is_empty() {
            return;
        }
        let colors = theme
            .entry(COLORS_KEY)
            .or_insert_with(|| Value::Object(Map::new()));
        if !colors.is_object() {
            *colors = Value::Object(Map::new());
        }
        let Value::Object(colors) = colors else {
            unreachable!("`colors` was made an object above");
        };
        for (key, value) in &self.colours {
            match value {
                Some(value) => {
                    colors.insert(key.clone(), Value::String(value.clone()));
                }
                None => {
                    colors.shift_remove(key);
                }
            }
        }
    }
}

/// The name a copy of the theme called `source` starts with: the first of "`source` (copy)",
/// "`source` (copy 2)" and so on that none of `taken` has, ignoring case as theme names are
/// unique.
pub fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.into_iter().map(theme_name_key).collect();
    first_free_name(
        format!("{source} (copy)"),
        |number| format!("{source} (copy {number})"),
        |name| taken.contains(&theme_name_key(name)),
    )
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
    #[error("the theme file {path} holds {count} themes in `{THEMES_KEY}`, not exactly one{}", split_hint(*.count))]
    ThemeCount { path: PathBuf, count: usize },
    /// An entry of an imported theme set's `themes` array that is not a theme object.
    #[error("the theme set {path} has `{THEMES_KEY}[{index}]` {value}, not a theme object")]
    NotThemeObject {
        path: PathBuf,
        index: usize,
        value: Value,
    },
    #[error("the theme in {path} has `{NAME_KEY}` {}, not a non-empty string", shown(.value.as_ref()))]
    Name { path: PathBuf, value: Option<Value> },
    #[error("the theme in {} has `{NAME_KEY}` {:?}, a name reserved for the built-in themes and the Default setting", .theme.path.display(), .theme.name)]
    BuiltInName { theme: Box<StoredTheme> },
    #[error("the theme in {} has `{NAME_KEY}` {:?}, as does the theme in {with}", .theme.path.display(), .theme.name)]
    NameClash {
        theme: Box<StoredTheme>,
        with: PathBuf,
    },
    #[error("the theme in {path} has `{MODE_KEY}` {}, not \"light\" or \"dark\"", shown(.value.as_deref()))]
    Mode {
        path: PathBuf,
        name: String,
        value: Option<Box<Value>>,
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
            | Self::NotThemeObject { path, .. }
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

/// What a file of several themes is told to do: be imported, which splits it into one file per
/// theme. A file of none has nothing to split.
fn split_hint(count: usize) -> &'static str {
    if count > 1 {
        "; import it to split it into one file per theme"
    } else {
        ""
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
    /// The bytes of every listed file as this listing read them. A file that could not be read
    /// has none.
    pub contents: HashMap<PathBuf, Arc<[u8]>>,
}

/// The custom themes of one data directory.
#[derive(Clone, Debug)]
pub struct ThemeStore {
    dir: PathBuf,
    /// The names reserved for the built-in themes and the Default setting, which no custom theme
    /// may take.
    built_ins: Vec<String>,
}

impl ThemeStore {
    /// The store of the data directory at `data_dir`, whose themes may not take the reserved
    /// names `built_ins`.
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
            if let Some(contents) = &file.contents {
                listing
                    .contents
                    .insert(file.path().to_owned(), contents.clone());
            }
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

    /// The names reserved for the built-in themes and the Default setting, which no custom theme
    /// may take.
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
        self.persist_new(&slug, &contents, None)
    }

    /// Saves the theme editor's draft into the theme file at `path` and returns where the theme
    /// is now. The file is read again first and must still hold `baseline`, what the editor last
    /// saw in it, so a change made since is never overwritten or merged unseen. `edit` is written
    /// into the theme object the file holds, so every key it does not name, including keys set
    /// by hand and unknown ones, is kept, as is the rest of the theme set; an edit that changes
    /// nothing leaves the file untouched. `draft` is the whole draft, written where there is no
    /// theme object to edit: as a new file, as [`Self::insert`] writes one, when the file is gone,
    /// and over the file when it no longer holds a theme set of one theme.
    ///
    /// A new name, even one differing only in case, renames the theme: its file is written whole
    /// under a slug of the new name, as [`Self::insert`] names a file, and the old file is
    /// removed only once the new one is on disk. The rename is done once the new file is written:
    /// an old file that then cannot be removed is reported in [`SavedTheme::leftover`], still
    /// holding the theme under its old name. Otherwise the file is replaced whole, by renaming a
    /// file written beside it.
    ///
    /// Errors with [`ThemeWriteError::Changed`] when the file no longer holds `baseline`, with
    /// [`ThemeWriteError::NameTaken`] when the new name is another theme file's or a built-in's,
    /// ignoring case, with [`ThemeWriteError::Invalid`] when the file cannot be read or the
    /// edited theme fails the store's checks, and otherwise when the folder cannot be listed or a
    /// file cannot be written.
    pub fn save(
        &self,
        path: &Path,
        baseline: &ThemeBaseline,
        edit: &ThemeEdit,
        draft: Map<String, Value>,
    ) -> Result<SavedTheme, ThemeWriteError> {
        let current = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(source) if source.kind() == io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(ThemeFileError::Read {
                    path: path.to_owned(),
                    source,
                }
                .into());
            }
        };
        let parsed = current
            .as_deref()
            .map(|bytes| parse_theme_set(path.to_owned(), bytes));
        if !baseline.holds(current.as_deref(), parsed.as_ref()) {
            return Err(ThemeWriteError::Changed {
                path: path.to_owned(),
            });
        }
        let unchanged = || SavedTheme {
            path: path.to_owned(),
            leftover: None,
        };
        let Some(parsed) = parsed else {
            return Ok(SavedTheme {
                path: self.insert(&edit.name, draft)?,
                leftover: None,
            });
        };
        let (mut set, theme, renamed) = match parsed {
            Ok(ThemeSetFile { set, theme }) => {
                let mut edited = theme.clone();
                edit.apply(&mut edited);
                if edited == theme {
                    return Ok(unchanged());
                }
                let renamed = theme.get(NAME_KEY).and_then(Value::as_str) != Some(&edit.name);
                (set, edited, renamed)
            }
            // A file that no longer holds a theme set of one theme has nothing to keep, so the
            // whole draft takes its place, in the same file.
            Err(_) => {
                let mut theme = draft;
                edit.apply(&mut theme);
                let mut set = Map::new();
                set.insert(NAME_KEY.to_owned(), Value::String(edit.name.clone()));
                (set, theme, false)
            }
        };
        if renamed {
            let taken = self
                .named_files()?
                .iter()
                .filter(|(_, other)| other != path)
                .map(|(name, _)| name)
                .chain(&self.built_ins)
                .any(|taken| same_theme_name(taken, &edit.name));
            if taken {
                return Err(ThemeWriteError::NameTaken {
                    name: edit.name.clone(),
                });
            }
        }
        let checked = named_theme(path.to_owned(), &edit.name, theme, &self.built_ins)?;
        set.insert(
            THEMES_KEY.to_owned(),
            Value::Array(vec![Value::Object(checked.theme)]),
        );
        let contents = pretty_json(set);
        if !renamed {
            self.persist_over(path, &contents)?;
            return Ok(unchanged());
        }
        let new_path = self.persist_new(&theme_file_slug(&edit.name), &contents, Some(path))?;
        let leftover = if new_path == path {
            None
        } else {
            let removed = fs::remove_file(path);
            left_over(path.to_owned(), removed)
        };
        Ok(SavedTheme {
            path: new_path,
            leftover,
        })
    }

    /// Writes `contents` to the first free file named with `slug`, trying the names
    /// [`theme_file_name`] gives in turn, and returns its path. `own` is the file the contents
    /// replace, if any, which counts as free. The contents are written whole under a temporary
    /// name first, never take the place of another file, and are durable in the folder when this
    /// returns.
    fn persist_new(
        &self,
        slug: &str,
        contents: &[u8],
        own: Option<&Path>,
    ) -> Result<PathBuf, ThemeWriteError> {
        let mut number = 1;
        loop {
            let path = self.dir.join(theme_file_name(slug, number));
            let staged = self.staged(contents)?;
            let persisted = if own == Some(path.as_path()) {
                staged.persist(&path).map(drop)
            } else {
                staged.persist_noclobber(&path).map(drop)
            };
            match persisted {
                Ok(()) => {
                    self.sync()?;
                    return Ok(path);
                }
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
    /// [`ThemeWriteError::Ambiguous`] when more than one has it, which then leaves every file as
    /// it is, with [`ThemeWriteError::Invalid`] when the theme fails the store's checks, and
    /// otherwise when the folder cannot be listed or the file cannot be written.
    pub fn replace(
        &self,
        name: &str,
        theme: Map<String, Value>,
    ) -> Result<PathBuf, ThemeWriteError> {
        let holders: Vec<(String, PathBuf)> = self
            .named_files()?
            .into_iter()
            .filter(|(stored, _)| same_theme_name(stored, name))
            .collect();
        let (stored_name, path) = match <[_; 1]>::try_from(holders) {
            Ok([holder]) => holder,
            Err(holders) if holders.is_empty() => {
                return Err(ThemeWriteError::Missing {
                    name: name.to_owned(),
                });
            }
            Err(holders) => {
                return Err(ThemeWriteError::Ambiguous {
                    name: name.to_owned(),
                    paths: holders.into_iter().map(|(_, path)| path).collect(),
                });
            }
        };
        let contents = theme_set_json(named_theme(
            path.clone(),
            &stored_name,
            theme,
            &self.built_ins,
        )?);
        self.persist_over(&path, &contents)?;
        Ok(path)
    }

    /// Replaces the file at `path` whole with `contents`, by renaming a file written beside it,
    /// and makes the change durable in the folder.
    fn persist_over(&self, path: &Path, contents: &[u8]) -> Result<(), ThemeWriteError> {
        self.staged(contents)?
            .persist(path)
            .map_err(|error| self.write_error(path, error.error))?;
        self.sync()
    }

    /// Syncs the themes folder, so the files renamed into it survive a crash.
    fn sync(&self) -> Result<(), ThemeWriteError> {
        sync_dir(&self.dir).map_err(|source| self.write_error(&self.dir, source))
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

/// Syncs the folder `dir` itself. On Unix a file renamed into a folder, or removed from it, is
/// durable only once the folder is synced, so a crash after a rename's removal of the old file
/// could otherwise keep the removal and lose the new file. Elsewhere a rename is durable on its
/// own and this does nothing.
fn sync_dir(dir: &Path) -> io::Result<()> {
    if cfg!(unix) {
        fs::File::open(dir)?.sync_all()
    } else {
        Ok(())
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
    /// The file's bytes, when it could be read.
    contents: Option<Arc<[u8]>>,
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
    let contents: Arc<[u8]> = match fs::read(&path) {
        Ok(bytes) => bytes.into(),
        Err(source) => {
            return CheckedFile {
                name: None,
                theme: Err(ThemeFileError::Read { path, source }),
                contents: None,
            };
        }
    };
    let failed = |error| CheckedFile {
        name: None,
        theme: Err(error),
        contents: Some(contents.clone()),
    };
    let theme = match parse_theme_set(path.clone(), &contents) {
        Ok(file) => file.theme,
        Err(error) => return failed(error),
    };
    let name = match theme.get(NAME_KEY) {
        Some(Value::String(name)) if !name.trim().is_empty() => name.clone(),
        value => {
            let value = value.cloned();
            return failed(ThemeFileError::Name { path, value });
        }
    };
    CheckedFile {
        name: Some(name.clone()),
        theme: check_theme(path, name, theme, built_ins),
        contents: Some(contents),
    }
}

/// A theme set file with its one theme object taken out. The set keeps its `themes` key where
/// the file has it, so a theme put back under it keeps the file's key order.
struct ThemeSetFile {
    set: Map<String, Value>,
    theme: Map<String, Value>,
}

/// The theme set `bytes`, read from the file at `path`, with the one theme object its `themes`
/// array holds taken out. Bytes that are not UTF-8 cannot be read as `JSON`.
fn parse_theme_set(path: PathBuf, bytes: &[u8]) -> Result<ThemeSetFile, ThemeFileError> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let source = io::Error::new(io::ErrorKind::InvalidData, error);
            return Err(ThemeFileError::Read { path, source });
        }
    };
    let set: Value = match serde_json::from_str(text) {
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
    let Value::Object(mut set) = set else {
        return Err(ThemeFileError::NotThemeSet { path, value: None });
    };
    match only_theme(&mut set) {
        Ok(theme) => Ok(ThemeSetFile { set, theme }),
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
            let value = value.cloned().map(Box::new);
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

/// The one theme of the theme set `set`, taken out of its `themes` array.
fn only_theme(set: &mut Map<String, Value>) -> Result<Map<String, Value>, OnlyTheme> {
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

/// Where [`ThemeStore::save`] left a theme.
#[derive(Debug)]
pub struct SavedTheme {
    /// The theme's file.
    pub path: PathBuf,
    /// The old file of a renamed theme, when it could not be removed.
    pub leftover: Option<LeftoverThemeFile>,
}

/// The old file of a renamed theme that could not be removed. It still holds the theme under
/// its old name, so the folder lists it as a theme of its own.
#[derive(Debug)]
pub struct LeftoverThemeFile {
    pub path: PathBuf,
    pub error: io::Error,
}

/// What removing `old`, the file a renamed theme moved out of, leaves behind. A file already
/// gone is no leftover.
fn left_over(old: PathBuf, removed: io::Result<()>) -> Option<LeftoverThemeFile> {
    match removed {
        Ok(()) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => Some(LeftoverThemeFile { path: old, error }),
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
    #[error("the theme name {name:?} is held by more than one file ({}); keep one of them to replace it", shown_paths(.paths))]
    Ambiguous { name: String, paths: Vec<PathBuf> },
    #[error("the theme file {path} changed on disk since it was read")]
    Changed { path: PathBuf },
    #[error("the theme is {value}, not a theme object")]
    NotThemeObject { value: Value },
    #[error(transparent)]
    List(#[from] ThemeStoreError),
    #[error("cannot write the theme file {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn shown_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a save expects the theme file it writes to hold still: what the theme editor last saw
/// in it.
#[derive(Clone, Debug, PartialEq)]
pub enum ThemeBaseline {
    /// A theme set of one theme whose object is this. A file that only reformats the object or
    /// reorders its keys still holds it.
    Theme(Map<String, Value>),
    /// Exactly these bytes, or no file at all for `None`.
    Contents(Option<Arc<[u8]>>),
}

impl ThemeBaseline {
    /// Whether a file whose bytes are `current`, `None` when there is no file, and which parsed
    /// as `parsed`, still holds this.
    fn holds(
        &self,
        current: Option<&[u8]>,
        parsed: Option<&Result<ThemeSetFile, ThemeFileError>>,
    ) -> bool {
        match self {
            Self::Theme(theme) => matches!(parsed, Some(Ok(file)) if file.theme == *theme),
            Self::Contents(contents) => current == contents.as_deref(),
        }
    }
}

/// `theme`, the `index`th entry of the `themes` array of the theme set at `path` to be imported,
/// once it is a theme object that passes the checks a file of the themes folder passes on its
/// own: a non-empty name, a light or dark mode and known app colours. A name a built-in or
/// stored theme has is a collision for the import to resolve, not a fault. Errors with the
/// [`ThemeFileError`] naming the key and value at fault.
pub fn check_import(
    path: &Path,
    index: usize,
    theme: &Value,
) -> Result<StoredTheme, ThemeFileError> {
    let Value::Object(theme) = theme else {
        return Err(ThemeFileError::NotThemeObject {
            path: path.to_owned(),
            index,
            value: theme.clone(),
        });
    };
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
fn theme_set_json(theme: StoredTheme) -> Vec<u8> {
    let mut set = Map::new();
    set.insert(NAME_KEY.to_owned(), Value::String(theme.name));
    set.insert(
        THEMES_KEY.to_owned(),
        Value::Array(vec![Value::Object(theme.theme)]),
    );
    pretty_json(set)
}

/// The theme set `set`, pretty-printed for hand editing.
#[expect(
    clippy::expect_used,
    reason = "a JSON value always serializes, since its object keys are strings"
)]
fn pretty_json(set: Map<String, Value>) -> Vec<u8> {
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

/// How long the themes folder must stay quiet before [`ThemeChanges`] reports a change. An editor
/// saves a file in steps a few milliseconds apart (truncating it and writing it, or writing a
/// temporary file and renaming it over the old one), so this long a pause reports one save as one
/// change and never reads a file half written, while a hand edit still shows within a tenth of a
/// second.
const SETTLE: Duration = Duration::from_millis(100);

/// Why the themes folder cannot be watched.
#[derive(Debug, thiserror::Error)]
pub enum ThemeWatchError {
    #[error("cannot resolve the data directory {path} to watch its themes folder")]
    DataDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot watch {path} for changes to the themes folder")]
    Watch {
        path: PathBuf,
        #[source]
        source: notify::Error,
    },
    #[error("cannot start the thread that settles changes to the themes folder")]
    Thread(#[source] io::Error),
}

/// The change stream of a [`ThemeStore`]'s themes folder, fed by a filesystem watcher. Dropping
/// it stops the watch.
pub struct ThemeChanges {
    settled: tokio::sync::mpsc::Receiver<()>,
    /// Held only to keep the watch alive. The thread that settles events holds it weakly, to
    /// watch the folder again when the folder itself is created, removed or renamed.
    _watcher: Arc<Mutex<RecommendedWatcher>>,
}

impl ThemeChanges {
    /// Waits until the themes folder has changed and then stayed quiet for `SETTLE`:
    /// a file in it was added, written, removed or renamed, or the folder itself was created,
    /// removed or renamed. Any number of changes made before the call are reported as one, so a
    /// caller that reads the folder after each return never misses one. Returns `true` for a
    /// change and `false` once the watch has stopped. Works on any executor.
    pub async fn changed(&mut self) -> bool {
        self.settled.recv().await.is_some()
    }
}

impl ThemeStore {
    /// Starts watching the themes folder, whether or not it exists yet: the data directory is
    /// watched for the folder itself, and the folder, while it exists, for its files. The app's
    /// own writes are reported like any other change. Returns an error when the data directory
    /// cannot be resolved or watched, or the folder exists and cannot be watched.
    pub fn watch(&self) -> Result<ThemeChanges, ThemeWatchError> {
        #[expect(
            clippy::expect_used,
            reason = "the themes folder is always a child of the data directory"
        )]
        let data_dir = self.dir.parent().expect("the themes folder has a parent");
        // Watchers such as FSEvents report resolved paths, which the events are matched against.
        let data_dir = fs::canonicalize(data_dir).map_err(|source| ThemeWatchError::DataDir {
            path: data_dir.to_owned(),
            source,
        })?;
        let folder = data_dir.join(THEMES_DIR);
        let (touch, touches) = mpsc::channel();
        let watched = folder.clone();
        let mut watcher = notify::recommended_watcher(move |event| {
            if let Some(touched) = touched(event, &watched) {
                // The settling thread stops only once no one listens, so there is no one to tell.
                touch.send(touched).ok();
            }
        })
        .map_err(|source| ThemeWatchError::Watch {
            path: data_dir.clone(),
            source,
        })?;
        let folder_exists = folder.is_dir();
        for path in std::iter::once(&data_dir).chain(folder_exists.then_some(&folder)) {
            watcher
                .watch(path, RecursiveMode::NonRecursive)
                .map_err(|source| ThemeWatchError::Watch {
                    path: path.clone(),
                    source,
                })?;
        }
        let watcher = Arc::new(Mutex::new(watcher));
        let (settle, settled) = tokio::sync::mpsc::channel(1);
        let held = Arc::downgrade(&watcher);
        thread::Builder::new()
            .name("theme-watch".to_owned())
            .spawn(move || settle_changes(&touches, &settle, &held, &folder))
            .map_err(ThemeWatchError::Thread)?;
        Ok(ThemeChanges {
            settled,
            _watcher: watcher,
        })
    }
}

/// What a filesystem event touched of the themes folder.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Touched {
    /// A file in the folder.
    File,
    /// The folder itself, or possibly anything: its watch may have to move.
    Folder,
}

/// What `event` touched of the themes folder at `folder`, if anything. Reading a file raises
/// access events, so those are left out, or reading the folder after a change would report
/// another.
fn touched(event: notify::Result<Event>, folder: &Path) -> Option<Touched> {
    let event = match event {
        Ok(event) => event,
        Err(error) => {
            // Events may have been lost, so the folder is read and watched again from scratch.
            tracing::warn!(path = %folder.display(), error = %error_chain(&error), "theme_store.watch");
            return Some(Touched::Folder);
        }
    };
    if event.need_rescan() {
        return Some(Touched::Folder);
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    if event.paths.iter().any(|path| path == folder) {
        return Some(Touched::Folder);
    }
    event
        .paths
        .iter()
        .any(|path| path.parent() == Some(folder))
        .then_some(Touched::File)
}

/// Reports each burst of `touches` to `settled` once it has been quiet for [`SETTLE`], first
/// moving the watch of `watcher` to whatever is now at `folder` when the burst touched the folder
/// itself. A report made while the last one is still unread is dropped, since reading the folder
/// for the last one covers it. Returns once the watcher or the stream is dropped.
fn settle_changes(
    touches: &mpsc::Receiver<Touched>,
    settled: &tokio::sync::mpsc::Sender<()>,
    watcher: &Weak<Mutex<RecommendedWatcher>>,
    folder: &Path,
) {
    while let Ok(first) = touches.recv() {
        let mut folder_touched = first == Touched::Folder;
        loop {
            match touches.recv_timeout(SETTLE) {
                Ok(touched) => folder_touched |= touched == Touched::Folder,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if folder_touched {
            let Some(watcher) = watcher.upgrade() else {
                return;
            };
            let mut watcher = watcher.lock().unwrap_or_else(PoisonError::into_inner);
            rewatch(&mut watcher, folder);
        }
        if let Err(TrySendError::Closed(())) = settled.try_send(()) {
            return;
        }
    }
}

/// Watches whatever is at `folder` now, and nothing once it is gone, after the folder was
/// created, removed or renamed. A failure is logged: the files stay unwatched until the folder
/// changes again.
fn rewatch(watcher: &mut RecommendedWatcher, folder: &Path) {
    match watcher.unwatch(folder) {
        Ok(()) => {}
        // The folder was not watched, or its watch ended with it.
        Err(error) if matches!(error.kind, notify::ErrorKind::WatchNotFound) => {}
        Err(error) => {
            tracing::warn!(path = %folder.display(), error = %error_chain(&error), "theme_store.unwatch");
        }
    }
    if !folder.is_dir() {
        return;
    }
    match watcher.watch(folder, RecursiveMode::NonRecursive) {
        Ok(()) => {}
        // The folder went again before it could be watched, which is a change of its own.
        Err(error) if matches!(error.kind, notify::ErrorKind::PathNotFound) => {}
        Err(error) => {
            tracing::warn!(path = %folder.display(), error = %error_chain(&error), "theme_store.watch");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_themes_old_file_is_left_over_only_while_it_is_still_on_disk() {
        let old = PathBuf::from("themes/paper.json");
        assert!(left_over(old.clone(), Ok(())).is_none());
        assert!(
            left_over(old.clone(), Err(io::ErrorKind::NotFound.into())).is_none(),
            "a file already gone is no leftover"
        );
        let leftover = left_over(old.clone(), Err(io::ErrorKind::PermissionDenied.into()))
            .expect("a file that could not be removed is left over");
        assert_eq!(leftover.path, old);
        assert_eq!(leftover.error.kind(), io::ErrorKind::PermissionDenied);
    }

    fn event(kind: EventKind, path: PathBuf) -> notify::Result<Event> {
        Ok(Event::new(kind).add_path(path))
    }

    #[test]
    fn the_watcher_reports_changes_to_the_folder_and_its_files_but_never_reads() {
        let data_dir = PathBuf::from("/data");
        let folder = data_dir.join(THEMES_DIR);
        let child = folder.join("paper.json");
        let write = EventKind::Modify(notify::event::ModifyKind::Any);
        let read = EventKind::Access(notify::event::AccessKind::Any);

        assert!(touched(event(read, child.clone()), &folder).is_none());
        assert!(touched(event(write, data_dir.join("config.toml")), &folder).is_none());
        assert!(touched(event(write, child), &folder) == Some(Touched::File));
        assert!(touched(event(write, folder.clone()), &folder) == Some(Touched::Folder));
    }

    #[test]
    fn syncing_a_folder_succeeds_and_fails_only_where_folders_are_synced() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        sync_dir(dir.path()).expect("an existing folder syncs");
        let missing = sync_dir(&dir.path().join("missing"));
        assert_eq!(missing.is_err(), cfg!(unix), "{missing:?}");
    }
}
