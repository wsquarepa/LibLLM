//! Opening the main database as a writer, with what its migrations could not do said on stderr.

use std::path::Path;

use adamantine_app::data_dir::{DataDirError, MainDatabase};
use adamantine_app::unimported_regex::UnimportedRegexRules;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;

/// Opens the database of `data_dir` as [`adamantine_app::data_dir::open_database`] does, and
/// says on stderr what the open left out.
pub(crate) fn open_database(
    data_dir: &Path,
    key: Option<&DerivedKey>,
) -> Result<Database, DataDirError> {
    let opened = adamantine_app::data_dir::open_database(data_dir, key)?;
    warn_skipped_imports(&opened);
    Ok(opened.database)
}

/// Names on stderr each preset file the import left on disk, each `[[regex]]` entry removed
/// from `config.toml` without being imported, and each `[macros]` entry the import renamed or
/// that was removed without being imported. Every writing open of the database can be the one
/// that did any of these, so every such open must pass its report here.
pub(crate) fn warn_skipped_imports(opened: &MainDatabase) {
    warn_rejected_presets(&opened.rejected_presets);
    warn_unimported_regex_rules(opened.unimported_regex_rules.as_ref());
    for line in opened
        .macro_migration
        .iter()
        .flat_map(|report| report.lines())
    {
        eprintln!("Warning: {line}");
    }
}

fn warn_unimported_regex_rules(report: Option<&UnimportedRegexRules>) {
    match report {
        None => {}
        Some(UnimportedRegexRules::Saved { rules, file }) => {
            for rule in rules {
                eprintln!(
                    "Warning: regex rule {:?} (pattern {:?}, replacement {:?}) was removed from \
                     config.toml without being imported: regex rules are kept in the database \
                     now, so add it again in the desktop app's Library",
                    rule.name, rule.pattern, rule.replacement
                );
            }
            eprintln!(
                "Warning: the removed [[regex]] entries are saved in {}",
                file.display()
            );
        }
        Some(UnimportedRegexRules::Kept { rules, error }) => eprintln!(
            "Warning: {} [[regex]] entries stay in config.toml because their text could not be \
             saved first: {}",
            rules.len(),
            error_chain(error)
        ),
    }
}

fn warn_rejected_presets(rejected_presets: &[RejectedPresetFile]) {
    for rejected in rejected_presets {
        eprintln!(
            "Warning: preset file {} was not imported and stays on disk: {}",
            rejected.path.display(),
            error_chain(&rejected.reason)
        );
    }
}
