//! Process-boundary config state: data-directory resolution and config file load/save.
//! Separated from `adamantine-core` so that the
//! `test-support` feature (thread-local vs. `OnceLock` toggle) can be activated
//! by consumers' dev-dependencies without affecting the pure domain crate.

use std::path::{Path, PathBuf};
use std::time::Instant;

use adamantine_core::config::Config;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

/// Errors from process-boundary config operations.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// `set_data_dir` was called more than once in a production process.
    #[error("data directory override already set")]
    DataDirAlreadySet,
    /// The data directory could not be created.
    #[error("failed to create data directory {path}: {source}")]
    CreateDataDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The config file could not be read.
    #[error("failed to read config {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The config file contains invalid TOML or config values.
    #[error("failed to parse {path} at line {line}, column {column}: {message}", message = .source.message())]
    Parse {
        path: PathBuf,
        line: usize,
        column: usize,
        #[source]
        source: Box<toml::de::Error>,
    },
    /// The config file still has a setting that was removed in 4.0.
    #[error("{}", removed_keys_message(path, keys))]
    RemovedKeys {
        path: PathBuf,
        keys: Vec<&'static str>,
    },
    /// The config could not be parsed as an editable TOML document.
    #[error("failed to parse editable config at {path}")]
    RewriteParse {
        path: PathBuf,
        #[source]
        source: Box<toml_edit::TomlError>,
    },
    /// The config could not be serialized to TOML.
    #[error("failed to serialize config: {0}")]
    Serialize(#[source] toml::ser::Error),
    /// The config file could not be written to disk.
    #[error("failed to write config {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: adamantine_core::crypto::CryptoError,
    },
}

/// Top-level keys that 4.0 removed, replaced by `[appearance] theme_mode`.
const REMOVED_KEYS: [&str; 2] = ["theme", "theme_colors"];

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
        "{}: the {subject} {verb} removed in 4.0; delete {pronoun} and use [appearance] theme_mode = \"system\" | \"light\" | \"dark\"",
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
// must NOT read `data_dir()` / `salt_path()` there — capture paths on the
// thread that called `set_data_dir` and pass them in.
#[cfg(feature = "test-support")]
thread_local! {
    static DATA_DIR_OVERRIDE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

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

fn old_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("libllm").join("config.toml"))
}

pub fn migrate_config() {
    let new_path = config_path();
    if new_path.exists() {
        tracing::info!(result = "skipped", reason = "already_exists", path = %new_path.display(), "config.migrate");
        return;
    }

    let old_path = match old_config_path() {
        Some(p) if p.exists() => p,
        _ => {
            tracing::info!(
                result = "skipped",
                reason = "no_legacy_config",
                "config.migrate"
            );
            return;
        }
    };

    if let Some(parent) = new_path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        eprintln!("Warning: failed to create config directory: {e}");
    }

    if std::fs::rename(&old_path, &new_path).is_ok() {
        tracing::info!(result = "ok", from = %old_path.display(), to = %new_path.display(), "config.migrate");
        eprintln!("Config migrated to {}", new_path.display());
    } else {
        tracing::error!(result = "error", from = %old_path.display(), to = %new_path.display(), "config.migrate");
    }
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
    load_from_paths(path, None)
}

/// Reads config.toml from the data directory, or the legacy config location when
/// the data-directory file is absent, without moving or creating files.
///
/// Errors exactly as [`load`] does, naming whichever file was read.
pub fn load_read_only() -> Result<Config, ConfigError> {
    load_from_paths(&config_path(), old_config_path().as_deref())
}

fn load_from_paths(path: &Path, legacy_path: Option<&Path>) -> Result<Config, ConfigError> {
    let path = if path.exists() {
        path
    } else {
        legacy_path.filter(|legacy| legacy.exists()).unwrap_or(path)
    };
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
                    tracing::warn!(phase = "parse", result = "error", path = %path.display(), elapsed_ms = parse_elapsed_ms, error = %e, "config.load");
                    let offset = e.span().map_or(0, |span| span.start);
                    let (line, column) = line_column(&contents, offset);
                    Err(ConfigError::Parse {
                        path: path.to_path_buf(),
                        line,
                        column,
                        source: Box::new(e),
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
            tracing::error!(phase = "read", result = "error", path = %path.display(), elapsed_ms = read_elapsed_ms, error = %err, "config.load");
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

/// Serializes and atomically writes the config to `config.toml` in the data directory.
pub fn save(cfg: &Config) -> Result<(), ConfigError> {
    save_at(&config_path(), cfg)
}

fn save_at(path: &Path, cfg: &Config) -> Result<(), ConfigError> {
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
                        source: Box::new(source),
                    }
                })?;
            let old = toml::Table::try_from(previous).map_err(ConfigError::Serialize)?;
            let new = toml::Table::try_from(cfg).map_err(ConfigError::Serialize)?;
            let formatted = parse_document(path, &serialized)?;
            merge_config(document.as_table_mut(), &old, &new, formatted.as_table());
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

fn parse_document(path: &Path, contents: &str) -> Result<DocumentMut, ConfigError> {
    contents
        .parse()
        .map_err(|source| ConfigError::RewriteParse {
            path: path.to_path_buf(),
            source: Box::new(source),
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
pub fn rewrite_config(
    path: &Path,
    edit: impl FnOnce(&mut DocumentMut) -> bool,
) -> Result<(), ConfigError> {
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

#[cfg(test)]
mod tests {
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

        assert!(matches!(error, ConfigError::RewriteParse { .. }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let config = load_from_paths(&path, None).unwrap();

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

            let error = load_from_paths(&path, None).unwrap_err();
            let ConfigError::Parse {
                path: error_path,
                line,
                column,
                source,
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
            assert!(!source.message().is_empty());
            assert_eq!(
                error.to_string(),
                format!(
                    "failed to parse {} at line {expected_line}, column {expected_column}: {}",
                    path.display(),
                    source.message()
                )
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[test]
    fn load_rejects_removed_theme_keys_naming_each() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let migration = "and use [appearance] theme_mode = \"system\" | \"light\" | \"dark\"";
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

            let error = load_from_paths(&path, None).unwrap_err();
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

        let error = load_from_paths(&path, None).unwrap_err();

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
            "[appearance]\ntheme_mode = \"dark\"\n[window]\nwidth = 900.0\nsidebar_collapsed = true\n",
        )
        .unwrap();

        let config = load_from_paths(&path, None).unwrap();

        assert_eq!(
            config.appearance.theme_mode,
            adamantine_core::config::ThemeMode::Dark
        );
        assert_eq!(config.window.width, 900.0);
        assert!(config.window.sidebar_collapsed);
        assert_eq!(config.window.height, 800.0);
    }

    #[test]
    fn load_unreadable_file_reports_path_and_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, [0xff]).unwrap();

        let error = load_from_paths(&path, None).unwrap_err();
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
            error
                .to_string()
                .starts_with(&format!("failed to read config {}: ", path.display()))
        );
        assert_eq!(std::fs::read(&path).unwrap(), [0xff]);
    }

    #[test]
    fn read_only_load_uses_legacy_without_moving_it() {
        let root = tempfile::tempdir().unwrap();
        let data_config = root.path().join("data/config.toml");
        let legacy_config = root.path().join("legacy.toml");
        let contents = r#"api_url = "http://legacy.test/v1""#;
        std::fs::write(&legacy_config, contents).unwrap();

        let config = load_from_paths(&data_config, Some(&legacy_config)).unwrap();

        assert_eq!(config.api_url.as_deref(), Some("http://legacy.test/v1"));
        assert_eq!(std::fs::read_to_string(&legacy_config).unwrap(), contents);
        assert!(!data_config.parent().unwrap().exists());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn read_only_load_prefers_data_directory_config() {
        let root = tempfile::tempdir().unwrap();
        let data_config = root.path().join("config.toml");
        let legacy_config = root.path().join("legacy.toml");
        std::fs::write(&data_config, r#"api_url = "http://current.test/v1""#).unwrap();
        std::fs::write(&legacy_config, r#"api_url = "http://legacy.test/v1""#).unwrap();

        let config = load_from_paths(&data_config, Some(&legacy_config)).unwrap();

        assert_eq!(config.api_url.as_deref(), Some("http://current.test/v1"));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn read_only_load_rejects_malformed_legacy_config() {
        let root = tempfile::tempdir().unwrap();
        let data_config = root.path().join("data/config.toml");
        let legacy_config = root.path().join("legacy.toml");
        let contents = "tls_skip_verify = nope\n";
        std::fs::write(&legacy_config, contents).unwrap();

        let error = load_from_paths(&data_config, Some(&legacy_config)).unwrap_err();

        let ConfigError::Parse {
            path, line, column, ..
        } = &error
        else {
            panic!("expected a parse error, got {error:?}");
        };
        assert_eq!(path, &legacy_config);
        assert_eq!((*line, *column), (1, 19));
        assert_eq!(std::fs::read_to_string(&legacy_config).unwrap(), contents);
        assert!(!data_config.parent().unwrap().exists());
    }

    #[test]
    fn salt_path_under_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        set_data_dir(dir.path().to_path_buf()).ok();
        let path = salt_path();
        assert_eq!(path, dir.path().join(".salt"));
    }
}
