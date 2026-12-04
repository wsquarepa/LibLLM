//! Process-boundary config state: data-directory resolution and config file load/save.
//! Separated from `adamantine-core` so that the
//! `test-support` feature (thread-local vs. `OnceLock` toggle) can be activated
//! by consumers' dev-dependencies without affecting the pure domain crate.

#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use adamantine_core::config::Config;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::text::error_chain;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

/// Errors from process-boundary config operations.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// `set_data_dir` was called more than once in a production process.
    #[error("data directory override already set")]
    DataDirAlreadySet,
    /// The data directory could not be created.
    #[error("failed to create data directory {path}")]
    CreateDataDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The config file could not be read.
    #[error("failed to read config {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The config file contains invalid TOML or config values. The message drops a value it
    /// would quote, which can be a credential.
    #[error(
        "failed to parse {path} at line {line}, column {column}: {message}",
        message = adamantine_core::redact::serde_message(.parse_error.message())
    )]
    Parse {
        path: PathBuf,
        line: usize,
        column: usize,
        /// Not a [`std::error::Error::source`]: the message already gives its reason, and its
        /// `Display` repeats that beside an excerpt of the file, which can hold credentials.
        parse_error: Box<toml::de::Error>,
    },
    /// The config file still has a setting that was removed in 4.0.
    #[error("{}", removed_keys_message(path, keys))]
    RemovedKeys {
        path: PathBuf,
        keys: Vec<&'static str>,
    },
    /// The config could not be parsed as an editable TOML document.
    #[error(
        "failed to parse editable config at {path}, line {line}, column {column}: {message}",
        message = .parse_error.message()
    )]
    RewriteParse {
        path: PathBuf,
        line: usize,
        column: usize,
        /// Not a [`std::error::Error::source`], for the reason [`ConfigError::Parse`] gives.
        parse_error: Box<toml_edit::TomlError>,
    },
    /// The 3.x `[[regex]]` table is not a list of valid rules.
    #[error(
        "the [[regex]] table of {path} is not a list of valid 3.x regex rules: {message}",
        message = adamantine_core::redact::serde_message(.parse_error.message())
    )]
    LegacyRegex {
        path: PathBuf,
        /// Not a [`std::error::Error::source`], for the reason [`ConfigError::Parse`] gives.
        parse_error: Box<toml::de::Error>,
    },
    /// The 3.x `[macros]` table is not a table of names to template strings.
    #[error(
        "the [macros] table of {path} is not a table of 3.x macros: {message}",
        message = adamantine_core::redact::serde_message(.parse_error.message())
    )]
    LegacyMacros {
        path: PathBuf,
        /// Not a [`std::error::Error::source`], for the reason [`ConfigError::Parse`] gives.
        parse_error: Box<toml::de::Error>,
    },
    /// The config could not be serialized to TOML.
    #[error("failed to serialize config")]
    Serialize(#[source] toml::ser::Error),
    /// The config file could not be written to disk.
    #[error("failed to write config {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: adamantine_core::crypto::CryptoError,
    },
}

/// The key of the 3.x regex rule table, which 4.0 moved into the database.
pub const LEGACY_REGEX_KEY: &str = "regex";

/// The key of the 3.x macro table, which 4.0 moved into the database.
pub const LEGACY_MACROS_KEY: &str = "macros";

/// Top-level keys that 4.0 removed, replaced by `[appearance] theme`.
const REMOVED_KEYS: [&str; 2] = ["theme", "theme_colors"];

/// Settings 4.0 removed without a replacement, as `(table, key)`: an existing value is ignored
/// on read and dropped on the next save.
const DROPPED_KEYS: [(&str, &str); 1] = [("files", "summarize_mode")];

fn removed_keys_message(path: &Path, keys: &[&str]) -> String {
    let (subject, verb, pronoun) = match keys {
        [only] => (format!("'{only}' setting"), "was", "it"),
        _ => (
            format!("'{}' settings", keys.join("' and '")),
            "were",
            "them",
        ),
    };
    format!(
        "{}: the {subject} {verb} removed in 4.0; delete {pronoun} and use [appearance] theme = \"default\" | \"light\" | \"dark\"",
        path.display()
    )
}

/// Returns the removed top-level keys present in `contents`. Syntax errors yield an empty list:
/// the strict parse that follows reports them with their line and column.
fn find_removed_keys(contents: &str) -> Vec<&'static str> {
    let Ok(table) = toml::from_str::<toml::Table>(contents) else {
        return Vec::new();
    };
    REMOVED_KEYS
        .into_iter()
        .filter(|key| table.contains_key(*key))
        .collect()
}

/// Directory name appended to the platform data directory when no override is set.
pub const DATA_DIR_NAME: &str = "adamantine";

/// Directory name used by 3.x releases under the same platform data directory.
pub const LEGACY_DATA_DIR_NAME: &str = "libllm";

fn platform_data_base() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The platform default data directory, ignoring any `set_data_dir` override.
pub fn default_data_dir() -> PathBuf {
    platform_data_base().join(DATA_DIR_NAME)
}

/// The 3.x default data directory that is moved to [`default_data_dir`] on first run.
pub fn legacy_default_data_dir() -> PathBuf {
    platform_data_base().join(LEGACY_DATA_DIR_NAME)
}

#[cfg(not(feature = "test-support"))]
static DATA_DIR_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

// Tests use a thread-local so parallel integration tests in the same binary
// can each pin their own tempdir without a global serialization lock. Any
// production code that runs on a worker thread (e.g. `tokio::task::spawn_blocking`)
// must NOT read `data_dir()` / `salt_path()` there. Instead, capture paths on the
// thread that called `set_data_dir` and pass them in.
#[cfg(feature = "test-support")]
thread_local! {
    static DATA_DIR_OVERRIDE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Overrides [`data_dir`] for the rest of the process.
///
/// # Errors
///
/// [`ConfigError::DataDirAlreadySet`] on a second call: the override is set once per process.
/// Under the `test-support` feature the override is per thread and may be set again.
#[cfg(not(feature = "test-support"))]
pub fn set_data_dir(path: PathBuf) -> Result<(), ConfigError> {
    DATA_DIR_OVERRIDE
        .set(path)
        .map_err(|_| ConfigError::DataDirAlreadySet)
}

#[cfg(feature = "test-support")]
pub fn set_data_dir(path: PathBuf) -> Result<(), ConfigError> {
    DATA_DIR_OVERRIDE.with(|cell| {
        *cell.borrow_mut() = Some(path);
    });
    Ok(())
}

#[cfg(not(feature = "test-support"))]
pub fn data_dir() -> PathBuf {
    DATA_DIR_OVERRIDE
        .get()
        .cloned()
        .unwrap_or_else(default_data_dir)
}

#[cfg(feature = "test-support")]
pub fn data_dir() -> PathBuf {
    DATA_DIR_OVERRIDE.with(|cell| cell.borrow().clone().unwrap_or_else(default_data_dir))
}

pub fn salt_path() -> PathBuf {
    data_dir().join(".salt")
}

pub fn ensure_dirs() -> Result<(), ConfigError> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|source| ConfigError::CreateDataDir { path: dir, source })
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

/// Reads and parses `config.toml` from the data directory.
///
/// Returns defaults only when the file is missing. Returns a `ConfigError` for
/// other read failures or invalid TOML, including the path and parse location.
pub fn load() -> Result<Config, ConfigError> {
    load_at(&config_path())
}

/// Loads the config at an explicit path with the same defaults and errors as [`load`].
pub fn load_at(path: &Path) -> Result<Config, ConfigError> {
    let read_start = Instant::now();
    match std::fs::read_to_string(path) {
        Ok(contents) => {
            let read_elapsed_ms = read_start.elapsed().as_secs_f64() * 1000.0;
            tracing::info!(phase = "read", result = "ok", path = %path.display(), bytes = contents.len(), elapsed_ms = read_elapsed_ms, "config.load");
            let removed_keys = find_removed_keys(&contents);
            if !removed_keys.is_empty() {
                tracing::warn!(phase = "parse", result = "removed_keys", path = %path.display(), keys = ?removed_keys, "config.load");
                return Err(ConfigError::RemovedKeys {
                    path: path.to_path_buf(),
                    keys: removed_keys,
                });
            }
            let parse_start = Instant::now();
            match toml::from_str(&contents) {
                Ok(cfg) => {
                    let parse_elapsed_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
                    tracing::info!(phase = "parse", result = "ok", path = %path.display(), elapsed_ms = parse_elapsed_ms, "config.load");
                    Ok(cfg)
                }
                Err(e) => {
                    let parse_elapsed_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
                    let offset = e.span().map_or(0, |span| span.start);
                    let (line, column) = line_column(&contents, offset);
                    // The error's `Display` quotes the line it stopped at, which can hold
                    // credentials, so only its reason is logged.
                    tracing::warn!(phase = "parse", result = "error", path = %path.display(), elapsed_ms = parse_elapsed_ms, line, column, error = e.message(), "config.load");
                    Err(ConfigError::Parse {
                        path: path.to_path_buf(),
                        line,
                        column,
                        parse_error: Box::new(e),
                    })
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let read_elapsed_ms = read_start.elapsed().as_secs_f64() * 1000.0;
            tracing::info!(phase = "read", result = "missing", path = %path.display(), elapsed_ms = read_elapsed_ms, "config.load");
            Ok(Config::default())
        }
        Err(err) => {
            let read_elapsed_ms = read_start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(phase = "read", result = "error", path = %path.display(), elapsed_ms = read_elapsed_ms, error = %error_chain(&err), "config.load");
            Err(ConfigError::Read {
                path: path.to_path_buf(),
                source: err,
            })
        }
    }
}

/// Converts a byte offset to a one-based line and character column, clamping at EOF.
fn line_column(contents: &str, offset: usize) -> (usize, usize) {
    contents
        .char_indices()
        .take_while(|(index, _)| *index < offset)
        .fold((1, 1), |(line, column), (_, ch)| match ch {
            '\n' => (line + 1, 1),
            _ => (line, column + 1),
        })
}

/// Serializes every write of a config file in this process with the read it was based on, so
/// two writers cannot each save a copy read before the other's save and undo it.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

fn write_lock() -> MutexGuard<'static, ()> {
    // The lock guards no data and every write is atomic, so a writer that panicked while
    // holding it left nothing half-written.
    WRITE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A config read for a change, holding this process's config write lock until it is saved or
/// dropped. Dropping it unsaved writes nothing. Every other config write in the process,
/// [`save`], [`save_at`], [`rewrite_config`] and another edit, waits for it, so a write made
/// in between cannot be lost; never call one of them on the thread that holds an edit, or it
/// waits forever.
pub struct ConfigEdit {
    path: PathBuf,
    config: Config,
    _lock: MutexGuard<'static, ()>,
}

impl ConfigEdit {
    /// Saves the edited config with [`save_at`]'s comment-keeping merge and errors, then
    /// releases the lock.
    pub fn save(self) -> Result<(), ConfigError> {
        save_unlocked(&self.path, &self.config)
    }
}

impl Deref for ConfigEdit {
    type Target = Config;

    fn deref(&self) -> &Config {
        &self.config
    }
}

impl DerefMut for ConfigEdit {
    fn deref_mut(&mut self) -> &mut Config {
        &mut self.config
    }
}

/// Reads `config.toml` in the data directory for a change; see [`edit_at`].
pub fn edit() -> Result<ConfigEdit, ConfigError> {
    edit_at(&config_path())
}

/// Takes the config write lock, then loads the config at `path` with [`load_at`]'s defaults
/// and errors, for a change that [`ConfigEdit::save`] writes. A load error releases the lock.
pub fn edit_at(path: &Path) -> Result<ConfigEdit, ConfigError> {
    let lock = write_lock();
    let config = load_at(path)?;
    Ok(ConfigEdit {
        path: path.to_path_buf(),
        config,
        _lock: lock,
    })
}

/// Serializes and atomically writes the config to `config.toml` in the data directory. A
/// change to the file's current settings goes through [`edit`] instead, which covers the read.
pub fn save(cfg: &Config) -> Result<(), ConfigError> {
    save_at(&config_path(), cfg)
}

/// Serializes and atomically writes the config to `path`, with the same comment-keeping merge
/// and errors as [`save`]. Waits for any [`ConfigEdit`] in the process.
pub fn save_at(path: &Path, cfg: &Config) -> Result<(), ConfigError> {
    let _lock = write_lock();
    save_unlocked(path, cfg)
}

fn save_unlocked(path: &Path, cfg: &Config) -> Result<(), ConfigError> {
    let serialize_start = Instant::now();
    let serialized = toml::to_string_pretty(cfg).map_err(ConfigError::Serialize)?;
    let toml_str = match std::fs::read_to_string(path) {
        Ok(contents) => {
            let mut document = parse_document(path, &contents)?;
            let previous: Config =
                toml::from_str(&contents).map_err(|source: toml::de::Error| {
                    let (line, column) =
                        line_column(&contents, source.span().map_or(0, |span| span.start));
                    ConfigError::Parse {
                        path: path.to_path_buf(),
                        line,
                        column,
                        parse_error: Box::new(source),
                    }
                })?;
            let old = toml::Table::try_from(previous).map_err(ConfigError::Serialize)?;
            let new = toml::Table::try_from(cfg).map_err(ConfigError::Serialize)?;
            let formatted = parse_document(path, &serialized)?;
            merge_config(document.as_table_mut(), &old, &new, formatted.as_table());
            drop_removed_settings(&mut document);
            document.to_string()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serialized,
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let serialize_elapsed_ms = serialize_start.elapsed().as_secs_f64() * 1000.0;
    let path_str = path.display().to_string();
    tracing::info!(
        phase = "serialize",
        result = "ok",
        path = path_str.as_str(),
        bytes = toml_str.len(),
        elapsed_ms = serialize_elapsed_ms,
        "config.save"
    );
    adamantine_core::timed_result!(
        tracing::Level::INFO,
        "config.save",
        phase = "write",
        path = path_str.as_str(),
        bytes = toml_str.len()
        ; {
            adamantine_core::crypto::write_atomic(path, toml_str.as_bytes())
                .map_err(|source| ConfigError::Write { path: path.to_path_buf(), source })
        }
    )
}

fn drop_removed_settings(document: &mut DocumentMut) {
    for (table, key) in DROPPED_KEYS {
        if let Some(table) = document.get_mut(table).and_then(Item::as_table_like_mut) {
            table.remove(key);
        }
    }
}

fn parse_document(path: &Path, contents: &str) -> Result<DocumentMut, ConfigError> {
    contents.parse().map_err(|error: toml_edit::TomlError| {
        let offset = error.span().map_or(0, |span| span.start);
        let (line, column) = line_column(contents, offset);
        ConfigError::RewriteParse {
            path: path.to_path_buf(),
            line,
            column,
            parse_error: Box::new(error),
        }
    })
}

fn merge_config(
    document: &mut dyn TableLike,
    old: &toml::Table,
    new: &toml::Table,
    formatted: &dyn TableLike,
) {
    for (key, previous) in old {
        if !new.contains_key(key) {
            if let (Some(previous), Some(current)) = (
                previous.as_table(),
                document.get_mut(key).and_then(Item::as_table_like_mut),
            ) {
                merge_config(current, previous, &toml::Table::new(), &Table::new());
                if !current.is_empty() {
                    continue;
                }
            }
            document.remove(key);
        }
    }
    for (key, formatted_item) in formatted.iter() {
        let previous = old.get(key);
        let next = new.get(key);
        if previous == next {
            continue;
        }
        if let (Some(previous), Some(next), Some(formatted_table)) = (
            previous.and_then(toml::Value::as_table),
            next.and_then(toml::Value::as_table),
            formatted_item.as_table_like(),
        ) {
            if document.get(key).is_none() {
                document.insert(key, Item::Table(Table::new()));
            }
            if let Some(current) = document.get_mut(key).and_then(Item::as_table_like_mut) {
                merge_config(current, previous, next, formatted_table);
                continue;
            }
        }
        let mut replacement = formatted_item.clone();
        if let Some(current) = document.get_mut(key) {
            if let (Some(current_value), Some(replacement_value)) =
                (current.as_value(), replacement.as_value_mut())
            {
                *replacement_value.decor_mut() = current_value.decor().clone();
            }
            *current = replacement;
        } else {
            document.insert(key, replacement);
        }
    }
}

/// Edits an existing config document and atomically replaces it if `edit` returns true.
/// Missing files are left absent. Read, parse and write failures include the config path.
/// Holds the config write lock from the read to the write, as [`ConfigEdit`] does.
pub fn rewrite_config(
    path: &Path,
    edit: impl FnOnce(&mut DocumentMut) -> bool,
) -> Result<(), ConfigError> {
    let _lock = write_lock();
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let mut document = parse_document(path, &contents)?;
    if edit(&mut document) {
        adamantine_core::crypto::write_atomic(path, document.to_string().as_bytes()).map_err(
            |source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            },
        )?;
    }
    Ok(())
}

/// The 3.x `[[regex]]` entries of `document`, the config at `path`, in order, or `None` when it
/// has none. Only the config rewrite after the regex rule import reads them, to remove them.
/// Errors with [`ConfigError::LegacyRegex`] when an entry is not a valid 3.x rule.
pub fn legacy_regex_rules(
    path: &Path,
    document: &DocumentMut,
) -> Option<Result<Vec<RegexRule>, ConfigError>> {
    let table = document.get(LEGACY_REGEX_KEY)?;
    let mut alone = DocumentMut::new();
    alone.insert(LEGACY_REGEX_KEY, table.clone());
    Some(
        toml::from_str::<Config>(&alone.to_string())
            .map(|config| config.regex)
            .map_err(|source| ConfigError::LegacyRegex {
                path: path.to_path_buf(),
                parse_error: Box::new(source),
            }),
    )
}

/// The 3.x `[macros]` table of `document`, the config at `path`, name to template, or `None`
/// when it has none. Only the config rewrite after the macro import reads it, to remove it.
/// Errors with [`ConfigError::LegacyMacros`] when it is not a table of strings.
pub fn legacy_macro_table(
    path: &Path,
    document: &DocumentMut,
) -> Option<Result<HashMap<String, String>, ConfigError>> {
    let table = document.get(LEGACY_MACROS_KEY)?;
    let mut alone = DocumentMut::new();
    alone.insert(LEGACY_MACROS_KEY, table.clone());
    Some(
        toml::from_str::<Config>(&alone.to_string())
            .map(|config| config.macros)
            .map_err(|source| ConfigError::LegacyMacros {
                path: path.to_path_buf(),
                parse_error: Box::new(source),
            }),
    )
}

/// The text of the 3.x `[[regex]]` entries of `document` whose zero-based position in the table
/// `keep` accepts, each as the user wrote it, comments and formatting included. `None` when the
/// document has no such table.
pub fn legacy_regex_text(
    document: &DocumentMut,
    mut keep: impl FnMut(usize) -> bool,
) -> Option<String> {
    let mut table = document.get(LEGACY_REGEX_KEY)?.clone();
    let mut position = 0;
    let mut next = || {
        position += 1;
        keep(position - 1)
    };
    if let Some(tables) = table.as_array_of_tables_mut() {
        tables.retain(|_| next());
    } else if let Some(array) = table.as_array_mut() {
        array.retain(|_| next());
    }
    let mut alone = DocumentMut::new();
    alone.insert(LEGACY_REGEX_KEY, table);
    Some(alone.to_string())
}

/// Replaces the string under `key` with what `replacement` returns for it, keeping the comments
/// around the value. Returns whether it changed. A missing key, a value that is not a string, and
/// a `None` from `replacement` all leave the document as it is.
pub fn replace_string(
    document: &mut DocumentMut,
    key: &str,
    replacement: impl FnOnce(&str) -> Option<String>,
) -> bool {
    let Some(value) = document.get_mut(key).and_then(Item::as_value_mut) else {
        return false;
    };
    let Some(new) = value.as_str().and_then(replacement) else {
        return false;
    };
    let decor = value.decor().clone();
    *value = Value::from(new);
    *value.decor_mut() = decor;
    true
}

/// Replaces the array of strings under `key` with what `replacement` returns for it, keeping the
/// comments around the array. Returns whether it changed. A missing key, a value that is not an
/// array of strings, and a `None` from `replacement` all leave the document as it is.
pub fn replace_string_array(
    document: &mut DocumentMut,
    key: &str,
    replacement: impl FnOnce(&[&str]) -> Option<Vec<String>>,
) -> bool {
    let Some(value) = document.get_mut(key).and_then(Item::as_value_mut) else {
        return false;
    };
    let Some(strings) = value
        .as_array()
        .and_then(|array| array.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
    else {
        return false;
    };
    let Some(new) = replacement(&strings) else {
        return false;
    };
    let decor = value.decor().clone();
    *value = Value::Array(new.into_iter().collect());
    *value.decor_mut() = decor;
    true
}

#[cfg(test)]
mod tests {
    use adamantine_core::text::error_chain;

    use super::*;

    #[test]
    fn save_keeps_comments_order_and_unchanged_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "# server\napi_url  =  'http://localhost:5001/v1' # endpoint\n\
                        tls_skip_verify = false # local server\n\
                        future_key = 'keep'\n\
                        default_persona = 'ada'\n\
                        \n# backup policy\n[backup]\nkeep_all_days  =  +5 # days\n";
        std::fs::write(&path, original).unwrap();
        let mut config = load_at(&path).unwrap();
        config.tls_skip_verify = true;
        config.default_persona = None;
        config.backup.keep_all_days = 9;

        save_at(&path, &config).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original
                .replace("= false", "= true")
                .replace("default_persona = 'ada'\n", "")
                .replace("+5", "9")
        );
    }

    #[test]
    fn concurrent_edits_lose_no_change() {
        const WRITERS: u32 = 8;
        const EDITS_EACH: u32 = 20;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        save_at(&path, &Config::default()).unwrap();
        let start = load_at(&path).unwrap().backup.keep_all_days;

        std::thread::scope(|scope| {
            for _ in 0..WRITERS {
                scope.spawn(|| {
                    for _ in 0..EDITS_EACH {
                        let mut edit = edit_at(&path).unwrap();
                        edit.backup.keep_all_days += 1;
                        edit.save().unwrap();
                    }
                });
            }
        });

        assert_eq!(
            load_at(&path).unwrap().backup.keep_all_days,
            start + WRITERS * EDITS_EACH
        );
    }

    #[test]
    fn a_summarize_mode_loads_ignored_and_is_dropped_on_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[files]\nsummarize_mode = \"eager\" # 3.x\nsummary_prompt = 'Be brief.'\n",
        )
        .unwrap();

        let config = load_at(&path).unwrap();
        save_at(&path, &config).unwrap();

        assert_eq!(config.files.summary_prompt, "Be brief.");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[files]\nsummary_prompt = 'Be brief.'\n"
        );
    }

    #[test]
    fn save_keeps_the_regex_table_the_database_has_yet_to_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "tls_skip_verify = false\n\n[[regex]]\nname = \"colour\"\n\
                        pattern = \"colour\"\nreplacement = \"color\"\n\
                        scope = [\"prompt_recv\"]\ntarget = [\"assistant\"]\n";
        std::fs::write(&path, original).unwrap();
        let mut config = load_at(&path).unwrap();
        assert_eq!(config.regex.len(), 1);
        config.tls_skip_verify = true;

        save_at(&path, &config).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original.replace("= false", "= true")
        );
    }

    #[test]
    fn save_keeps_the_macro_table_the_database_has_yet_to_import_even_from_a_default_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "[macros]\ntr = \"Translate {{1}}\"\n";
        std::fs::write(&path, original).unwrap();
        let config = Config {
            tls_skip_verify: true,
            ..Config::default()
        };

        save_at(&path, &config).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("tls_skip_verify = true\n{original}")
        );
    }

    #[test]
    fn legacy_regex_text_keeps_the_chosen_entries_as_written() {
        let document: DocumentMut = "name = 'x'\n\n# first\n[[regex]]\nname = 'a'  # one\n\n\
             # second\n[[regex]]\nname = 'b'\n\n[[regex]]\nname = 'c'\n"
            .parse()
            .unwrap();

        let text = legacy_regex_text(&document, |position| position != 0).unwrap();

        assert_eq!(
            text,
            "\n# second\n[[regex]]\nname = 'b'\n\n[[regex]]\nname = 'c'\n"
        );
        assert_eq!(legacy_regex_text(&DocumentMut::new(), |_| true), None);
    }

    #[test]
    fn byte_offsets_report_one_based_character_positions() {
        assert_eq!(line_column("abc", 0), (1, 1));
        assert_eq!(line_column("abc", 2), (1, 3));
        assert_eq!(line_column("abc\ndef", 4), (2, 1));
        assert_eq!(line_column("é界x", 5), (1, 3));
        assert_eq!(line_column("a\né", 99), (2, 2));
    }

    #[test]
    fn save_leaves_unreadable_toml_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "# user settings\ntls_skip_verify = nope\n";
        std::fs::write(&path, original).unwrap();

        let error = save_at(&path, &Config::default()).unwrap_err();

        assert!(
            matches!(error, ConfigError::RewriteParse { line: 2, .. }),
            "{error:?}"
        );
        assert!(!error_chain(&error).contains("nope"), "{error:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let config = load_at(&path).unwrap();

        assert_eq!(
            toml::to_string(&config).unwrap(),
            toml::to_string(&Config::default()).unwrap()
        );
        assert!(!path.exists());
    }

    #[test]
    fn load_malformed_file_reports_path_line_and_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (contents, expected_line, expected_column) in [
            (
                "api_url = \"http://127.0.0.1:1/v1\"\ntls_skip_verify = nope\n",
                2,
                19,
            ),
            ("?", 1, 2),
            ("# café\r\n\"é\" = ?\r\n", 2, 7),
            ("api_url = ", 1, 11),
            ("tls_skip_verify = \"yes\"\n", 1, 19),
        ] {
            std::fs::write(&path, contents).unwrap();

            let error = load_at(&path).unwrap_err();
            let ConfigError::Parse {
                path: error_path,
                line,
                column,
                parse_error,
            } = &error
            else {
                panic!("expected a parse error, got {error:?}");
            };
            assert_eq!(error_path, &path);
            assert_eq!(
                (*line, *column),
                (expected_line, expected_column),
                "{contents:?}: {error:?}"
            );
            assert!(!parse_error.message().is_empty());
            assert_eq!(
                error.to_string(),
                format!(
                    "failed to parse {} at line {expected_line}, column {expected_column}: {}",
                    path.display(),
                    adamantine_core::redact::serde_message(parse_error.message())
                )
            );
            assert_eq!(error_chain(&error), error.to_string());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[test]
    fn load_names_the_expected_type_of_a_wrongly_typed_value_without_quoting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "tls_skip_verify = \"hunter2\"\n").unwrap();

        let error = load_at(&path).unwrap_err();

        let chain = error_chain(&error);
        assert!(
            chain.ends_with("invalid type, expected a boolean"),
            "{chain}"
        );
        assert!(!chain.contains("hunter2"), "{chain}");
    }

    #[test]
    fn load_rejects_removed_theme_keys_naming_each() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let migration = "and use [appearance] theme = \"default\" | \"light\" | \"dark\"";
        for (contents, keys, expected_keys) in [
            (
                "theme = \"dark\"\n",
                vec!["theme"],
                "the 'theme' setting was removed in 4.0; delete it",
            ),
            (
                "[theme_colors]\nborder_focused = \"cyan\"\n",
                vec!["theme_colors"],
                "the 'theme_colors' setting was removed in 4.0; delete it",
            ),
            (
                "theme = \"dark\"\n[theme_colors]\ndimmed = \"gray\"\n",
                vec!["theme", "theme_colors"],
                "the 'theme' and 'theme_colors' settings were removed in 4.0; delete them",
            ),
        ] {
            std::fs::write(&path, contents).unwrap();

            let error = load_at(&path).unwrap_err();
            let ConfigError::RemovedKeys {
                path: error_path,
                keys: found,
            } = &error
            else {
                panic!("expected a removed-keys error, got {error:?}");
            };
            assert_eq!(error_path, &path);
            assert_eq!(found, &keys);
            assert_eq!(
                error.to_string(),
                format!("{}: {expected_keys} {migration}", path.display())
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[test]
    fn load_reports_a_syntax_error_before_removed_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "theme = \"dark\"\ntls_skip_verify = nope\n").unwrap();

        let error = load_at(&path).unwrap_err();

        assert!(
            matches!(error, ConfigError::Parse { line: 2, .. }),
            "{error:?}"
        );
    }

    #[test]
    fn load_reads_appearance_and_window_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[appearance]\ntheme = \"dark\"\nchat_width = \"wide\"\n[window]\nwidth = 900.0\nsidebar_collapsed = true\n",
        )
        .unwrap();

        let config = load_at(&path).unwrap();

        assert_eq!(
            config.appearance.theme,
            adamantine_core::config::ThemeChoice::Dark
        );
        assert_eq!(
            config.appearance.chat_width,
            adamantine_core::config::ChatWidth::Wide
        );
        assert_eq!(config.window.width, 900.0);
        assert!(config.window.sidebar_collapsed);
        assert_eq!(config.window.height, 800.0);
    }

    #[test]
    fn load_non_utf8_file_reports_path_and_invalid_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, [0xff]).unwrap();

        let error = load_at(&path).unwrap_err();
        let ConfigError::Read {
            path: error_path,
            source,
        } = &error
        else {
            panic!("expected a read error, got {error:?}");
        };
        assert_eq!(error_path, &path);
        assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            error_chain(&error).starts_with(&format!("failed to read config {}: ", path.display()))
        );
        assert_eq!(std::fs::read(&path).unwrap(), [0xff]);
    }

    #[test]
    fn salt_path_under_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        set_data_dir(dir.path().to_path_buf()).ok();
        let path = salt_path();
        assert_eq!(path, dir.path().join(".salt"));
    }
}
