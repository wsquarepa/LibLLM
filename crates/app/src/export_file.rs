//! Writing an exported item to the file the user chose, and the file name a save dialog suggests.

use std::path::{Path, PathBuf};

use adamantine_core::crypto::{CryptoError, write_atomic_shared};
use thiserror::Error;

/// An item as the Library writes it to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFile {
    pub name: String,
    /// The file name the save dialog suggests: the name, made safe to use as one.
    pub file_name: String,
    /// What the file holds.
    pub json: String,
}

impl ExportFile {
    /// The file of an item named `name` holding `json`. A name that leaves no file name takes
    /// `fallback_stem`.
    pub fn new(name: String, json: String, fallback_stem: &str) -> Self {
        Self {
            file_name: export_file_name(&name, fallback_stem),
            name,
            json,
        }
    }
}

/// Why [`write_export`] could not write the file.
#[derive(Debug, Error)]
#[error("could not write the file {}", path.display())]
pub struct ExportFileError {
    path: PathBuf,
    #[source]
    source: CryptoError,
}

/// Writes `json` to `path`, replacing any file there all at once, so a failed write leaves the
/// earlier file as it was. The replacement is a new file renamed over the path: a symbolic or
/// hard link there is replaced, not written through. On Unix the file gets mode 0666 narrowed
/// by the umask, as a file the user's own tools create, because an export is meant to be shared.
pub fn write_export(path: &Path, json: &str) -> Result<(), ExportFileError> {
    write_atomic_shared(path, json.as_bytes()).map_err(|source| ExportFileError {
        path: path.to_path_buf(),
        source,
    })
}

const EXPORT_EXTENSION: &str = ".json";

/// The device names Windows reserves in any capitalisation, with or without an extension.
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The file name for exporting an item named `name`: the name with every character that a major
/// file system refuses in a file name replaced by `_` (the path separators, the Windows reserved
/// characters and control characters), then `.json`. A name left blank or made of dots only
/// becomes `fallback_stem`, and a `_` follows a Windows reserved device name before its first dot.
pub(crate) fn export_file_name(name: &str, fallback_stem: &str) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return format!("{fallback_stem}{EXPORT_EXTENSION}");
    }
    let (device, rest) = stem.split_at(stem.find('.').unwrap_or(stem.len()));
    let device = device.trim_end();
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| device.eq_ignore_ascii_case(reserved))
    {
        format!("{device}_{rest}{EXPORT_EXTENSION}")
    } else {
        format!("{stem}{EXPORT_EXTENSION}")
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::text::error_chain;

    use super::*;

    #[test]
    fn a_good_export_write_replaces_the_earlier_file_and_a_failed_one_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("a directory is made");
        let file = dir.path().join("atlas.json");
        std::fs::write(&file, "earlier").expect("the earlier file is written");

        write_export(&file, "later").expect("the file is replaced");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "later");

        let missing = dir.path().join("missing").join("atlas.json");
        let error = write_export(&missing, "x").expect_err("a missing directory fails the write");
        let reported = error_chain(&error);
        assert!(
            reported.starts_with(&format!("could not write the file {}: ", missing.display())),
            "{reported}"
        );
        assert!(!missing.exists());
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        assert!(write_export(&dir.path().join("taken"), "x").is_err());
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            2,
            "no temporary file stays behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_exported_file_gets_the_mode_the_umask_gives_a_new_file_on_unix() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("a directory is made");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let reference = dir.path().join("reference");
        std::fs::File::create(&reference).expect("the reference file is created");
        let file = dir.path().join("atlas.json");

        write_export(&file, "{}").expect("the file is written");

        assert_eq!(mode(&file), mode(&reference), "0666 narrowed by the umask");
    }

    #[test]
    fn an_export_file_name_is_the_name_made_safe_with_a_json_extension() {
        assert_eq!(export_file_name("Atlas", "world-book"), "Atlas.json");
        assert_eq!(
            export_file_name("  My Lore  ", "world-book"),
            "My Lore.json"
        );
        assert_eq!(
            export_file_name("a/b\\c:d*e?f\"g<h>i|j", "world-book"),
            "a_b_c_d_e_f_g_h_i_j.json"
        );
        assert_eq!(export_file_name("Etc...", "world-book"), "Etc.json");
        assert_eq!(export_file_name("..", "world-book"), "world-book.json");
        assert_eq!(export_file_name("", "world-book"), "world-book.json");
    }

    #[test]
    fn an_export_file_name_suffixes_a_windows_reserved_device_name() {
        assert_eq!(export_file_name("con", "world-book"), "con_.json");
        assert_eq!(export_file_name("LPT1", "world-book"), "LPT1_.json");
        assert_eq!(export_file_name("Nul.old", "world-book"), "Nul_.old.json");
        assert_eq!(export_file_name("aux .", "world-book"), "aux_.json");
        assert_eq!(
            export_file_name("Aux .notes", "world-book"),
            "Aux_.notes.json"
        );
        assert_eq!(export_file_name("console", "world-book"), "console.json");
        assert_eq!(export_file_name("COM10", "world-book"), "COM10.json");
    }
}
