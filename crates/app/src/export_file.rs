//! Writing an export to the file the user chose, and the file name a save dialog suggests.

use std::path::{Path, PathBuf};

use adamantine_core::crypto::{CryptoError, write_atomic, write_atomic_shared};
use chrono::{Local, NaiveDate};
use thiserror::Error;

/// Who may read a written export on Unix (ADR-0020).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteMode {
    /// Only the owner, as the data directory: a conversation export.
    OwnerOnly,
    /// Mode 0666 narrowed by the umask, as the user's own tools create a file: a Library item,
    /// whose authored settings are meant to be shared.
    Shared,
}

/// An export as it is written to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFile {
    /// What the toast names as exported.
    pub name: String,
    /// The file name the save dialog suggests: the name, made safe to use as one.
    pub file_name: String,
    /// What the file holds.
    pub contents: Vec<u8>,
    pub mode: WriteMode,
}

impl ExportFile {
    /// The shared `.json` file of a Library item named `name` holding `json`. A name that leaves
    /// no file name takes `fallback_stem`.
    pub fn new(name: String, json: String, fallback_stem: &str) -> Self {
        Self {
            file_name: export_file_name(&name, fallback_stem, JSON_EXTENSION),
            name,
            contents: json.into_bytes(),
            mode: WriteMode::Shared,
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

/// Writes `contents` to `path`, replacing any file there all at once, so a failed write leaves
/// the earlier file as it was and no temporary file behind. The replacement is a new file
/// renamed over the path: a symbolic or hard link there is replaced, not written through. On
/// Unix the file gets the permissions `mode` names.
pub fn write_export(path: &Path, contents: &[u8], mode: WriteMode) -> Result<(), ExportFileError> {
    let written = match mode {
        WriteMode::OwnerOnly => write_atomic(path, contents),
        WriteMode::Shared => write_atomic_shared(path, contents),
    };
    written.map_err(|source| ExportFileError {
        path: path.to_path_buf(),
        source,
    })
}

const JSON_EXTENSION: &str = "json";

/// The device names Windows reserves in any capitalisation, with or without an extension.
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The file name for exporting something named `name`: the name with every character that a
/// major file system refuses in a file name replaced by `_` (the path separators, the Windows
/// reserved characters and control characters), then `.` and `extension`. A name left blank or
/// made of dots only becomes `fallback_stem`, and a `_` follows a Windows reserved device name
/// before its first dot.
pub(crate) fn export_file_name(name: &str, fallback_stem: &str, extension: &str) -> String {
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
        return format!("{fallback_stem}.{extension}");
    }
    let (device, rest) = stem.split_at(stem.find('.').unwrap_or(stem.len()));
    let device = device.trim_end();
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| device.eq_ignore_ascii_case(reserved))
    {
        format!("{device}_{rest}.{extension}")
    } else {
        format!("{stem}.{extension}")
    }
}

/// The file name the save dialog of Export database suggests: `adamantine-<YYYY-MM-DD>.sqlite`,
/// dated today in local time.
pub fn database_export_file_name() -> String {
    database_export_file_name_on(Local::now().date_naive())
}

fn database_export_file_name_on(day: NaiveDate) -> String {
    format!("adamantine-{}.sqlite", day.format("%Y-%m-%d"))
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

        write_export(&file, b"later", WriteMode::Shared).expect("the file is replaced");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "later");

        let missing = dir.path().join("missing").join("atlas.json");
        let error = write_export(&missing, b"x", WriteMode::Shared)
            .expect_err("a missing directory fails the write");
        let reported = error_chain(&error);
        assert!(
            reported.starts_with(&format!("could not write the file {}: ", missing.display())),
            "{reported}"
        );
        assert!(!missing.exists());
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        assert!(write_export(&dir.path().join("taken"), b"x", WriteMode::Shared).is_err());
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

        write_export(&file, b"{}", WriteMode::Shared).expect("the file is written");

        assert_eq!(mode(&file), mode(&reference), "0666 narrowed by the umask");
    }

    #[cfg(unix)]
    #[test]
    fn an_owner_only_export_can_be_read_by_its_owner_alone_on_unix() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("a directory is made");
        let file = dir.path().join("chat.md");

        write_export(&file, b"# Conversation", WriteMode::OwnerOnly).expect("the file is written");

        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn an_export_file_name_is_the_name_made_safe_with_a_json_extension() {
        assert_eq!(
            export_file_name("Atlas", "world-book", "json"),
            "Atlas.json"
        );
        assert_eq!(
            export_file_name("  My Lore  ", "world-book", "json"),
            "My Lore.json"
        );
        assert_eq!(
            export_file_name("a/b\\c:d*e?f\"g<h>i|j", "world-book", "json"),
            "a_b_c_d_e_f_g_h_i_j.json"
        );
        assert_eq!(export_file_name("Etc...", "world-book", "json"), "Etc.json");
        assert_eq!(
            export_file_name("..", "world-book", "json"),
            "world-book.json"
        );
        assert_eq!(
            export_file_name("", "world-book", "json"),
            "world-book.json"
        );
    }

    #[test]
    fn an_export_file_name_suffixes_a_windows_reserved_device_name() {
        assert_eq!(export_file_name("con", "world-book", "json"), "con_.json");
        assert_eq!(export_file_name("LPT1", "world-book", "json"), "LPT1_.json");
        assert_eq!(
            export_file_name("Nul.old", "world-book", "json"),
            "Nul_.old.json"
        );
        assert_eq!(export_file_name("aux .", "world-book", "json"), "aux_.json");
        assert_eq!(
            export_file_name("Aux .notes", "world-book", "json"),
            "Aux_.notes.json"
        );
        assert_eq!(
            export_file_name("console", "world-book", "json"),
            "console.json"
        );
        assert_eq!(
            export_file_name("COM10", "world-book", "json"),
            "COM10.json"
        );
    }

    #[test]
    fn a_database_export_is_named_after_its_day() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 3, 7).expect("a valid date");

        assert_eq!(
            database_export_file_name_on(day),
            "adamantine-2026-03-07.sqlite"
        );
    }
}
