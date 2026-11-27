//! Opening the main database as a writer, with what its migrations could not do said on stderr.

use std::path::Path;

use adamantine_app::data_dir::{DataDirError, Database};
use adamantine_core::crypto::DerivedKey;

/// Opens the database of `data_dir` as [`adamantine_app::data_dir::open_database`] does, and
/// names each preset file the import left on disk.
pub(crate) fn open_database(
    data_dir: &Path,
    key: Option<&DerivedKey>,
) -> Result<Database, DataDirError> {
    let opened = adamantine_app::data_dir::open_database(data_dir, key)?;
    for rejected in &opened.rejected_presets {
        eprintln!(
            "Warning: preset file {} was not imported and stays on disk: {}",
            rejected.path.display(),
            rejected.reason
        );
    }
    Ok(opened.database)
}
