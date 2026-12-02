//! The `[[regex]]` entries a config rewrite removes without importing, and the file that keeps
//! their text.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use adamantine_core::regex_rules::RegexRule;
use tempfile::NamedTempFile;
use thiserror::Error;

const FILE_PREFIX: &str = "regex-rules-not-imported-";

/// What removing the `[[regex]]` entries a database does not hold left behind.
#[derive(Debug)]
pub enum UnimportedRegexRules {
    /// The entries were removed from `config.toml`; `file` holds their original text.
    Saved {
        rules: Vec<RegexRule>,
        file: PathBuf,
    },
    /// The entries could not be saved, so they stay in `config.toml` and the next open tries
    /// again.
    Kept {
        rules: Vec<RegexRule>,
        error: SaveRegexRulesError,
    },
}

/// The file for the removed entries could not be written.
#[derive(Debug, Error)]
#[error("failed to write the removed [[regex]] entries beside {}", .directory.display())]
pub struct SaveRegexRulesError {
    pub directory: PathBuf,
    #[source]
    pub source: io::Error,
}

/// Writes `text` atomically to a new file in `directory` named after `stamp`, never replacing a
/// file already there: a name taken gets `-2`, `-3` and so on before the extension. Returns the
/// path written.
pub(crate) fn save_removed_entries(
    directory: &Path,
    stamp: &str,
    text: &str,
) -> Result<PathBuf, SaveRegexRulesError> {
    let fail = |source| SaveRegexRulesError {
        directory: directory.to_path_buf(),
        source,
    };
    let mut file = NamedTempFile::new_in(directory).map_err(fail)?;
    file.write_all(text.as_bytes()).map_err(fail)?;
    file.as_file().sync_all().map_err(fail)?;
    let mut attempt = 1;
    loop {
        let target = directory.join(file_name(stamp, attempt));
        match file.persist_noclobber(&target) {
            Ok(_) => return Ok(target),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                file = error.file;
                attempt += 1;
            }
            Err(error) => return Err(fail(error.error)),
        }
    }
}

/// `regex-rules-not-imported-<stamp>.toml` for the first attempt, then `...-<stamp>-2.toml`.
fn file_name(stamp: &str, attempt: u32) -> String {
    match attempt {
        1 => format!("{FILE_PREFIX}{stamp}.toml"),
        _ => format!("{FILE_PREFIX}{stamp}-{attempt}.toml"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_the_next_suffix_and_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let first = save_removed_entries(dir.path(), "20260101-000000", "one").unwrap();
        let second = save_removed_entries(dir.path(), "20260101-000000", "two").unwrap();
        let third = save_removed_entries(dir.path(), "20260101-000000", "three").unwrap();

        let names: Vec<_> = [&first, &second, &third]
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .into();
        assert_eq!(
            names,
            [
                "regex-rules-not-imported-20260101-000000.toml",
                "regex-rules-not-imported-20260101-000000-2.toml",
                "regex-rules-not-imported-20260101-000000-3.toml",
            ]
        );
        assert_eq!(std::fs::read_to_string(first).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(second).unwrap(), "two");
        assert_eq!(std::fs::read_to_string(third).unwrap(), "three");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn a_missing_directory_is_reported_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone");

        let error = save_removed_entries(&missing, "20260101-000000", "x").unwrap_err();

        assert_eq!(error.directory, missing);
        assert_eq!(error.source.kind(), io::ErrorKind::NotFound);
    }
}
