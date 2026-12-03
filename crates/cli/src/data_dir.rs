//! Opening the main database: as a writer, with what its migrations could not do said on stderr,
//! or read-only without the writer lock.

use std::path::Path;

use adamantine_app::data_dir::{DataDirError, MainDatabase};
use adamantine_app::unimported_regex::UnimportedRegexRules;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use anyhow::{Context, Result};
use zeroize::Zeroizing;

use crate::cli::Args;
use crate::validation::{self, KeyUse, UnlockSources};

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

/// Opens the existing database of the data directory through a read-only connection, in
/// `query_only` mode, without taking the writer lock: nothing is migrated or written. Errors with
/// [`adamantine_storage::DbError::Missing`] when there is no database,
/// [`adamantine_storage::DbError::SchemaOutdated`] when it has not been upgraded, and the errors of
/// unlocking and reading it.
pub(crate) fn open_read_only(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
) -> Result<Database> {
    let data_dir = args
        .data
        .clone()
        .unwrap_or_else(adamantine_config::data_dir);
    let db_path = data_dir.join("data.db");
    Database::require_existing(&db_path)?;

    let db = if args.no_encrypt {
        Database::open_for_reading(&db_path, None)?
    } else {
        let resolved =
            validation::resolve_derived_key(sources, &data_dir, passkey, KeyUse::ReadDatabase)?;
        match resolved.database {
            Some(database) => database,
            None => Database::open_for_reading(&db_path, Some(resolved.keys.db_key()))?,
        }
    };
    db.execute_batch("PRAGMA query_only = ON;")
        .context("failed to engage query_only mode")?;
    Ok(db)
}
