//! Opening the main database as a writer, with what its migrations could not do said on stderr.

use std::path::Path;

use adamantine_app::data_dir::DataDirError;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;

/// Opens the database of `data_dir` as [`adamantine_app::data_dir::open_database`] does, and
/// names each preset file the import left on disk.
pub(crate) fn open_database(
    data_dir: &Path,
    key: Option<&DerivedKey>,
) -> Result<Database, DataDirError> {
    let opened = adamantine_app::data_dir::open_database(data_dir, key)?;
    warn_rejected_presets(&opened.rejected_presets);
    Ok(opened.database)
}

/// Names on stderr each preset file that the import left on disk. Whatever opens the database
/// first runs the import, so every such open must pass its report here.
pub(crate) fn warn_rejected_presets(rejected_presets: &[RejectedPresetFile]) {
    for rejected in rejected_presets {
        eprintln!(
            "Warning: preset file {} was not imported and stays on disk: {}",
            rejected.path.display(),
            error_chain(&rejected.reason)
        );
    }
}
