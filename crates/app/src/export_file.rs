//! Writing an item to a JSON file the user shares: the file name to suggest and the write.

use std::path::{Path, PathBuf};

use adamantine_core::crypto::{CryptoError, write_atomic_shared};
use thiserror::Error;

const EXPORT_EXTENSION: &str = ".json";

/// An item as the Library writes it to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFile {
    /// The item's name, which the toast after the write names.
    pub name: String,
    /// The file name the save dialog suggests: the name, made safe to use as one.
    pub file_name: String,
    /// The file's JSON.
    pub json: String,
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

/// The device names Windows reserves in any capitalisation, with or without an extension.
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The file name for exporting an item named `name`: the name with every character that a major
/// file system refuses in a file name replaced by `_` (the path separators, the Windows reserved
/// characters and control characters), then `.json`. A name left blank or made of dots only
/// becomes `fallback_stem`, and a `_` follows a Windows reserved device name before its first
/// dot.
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
