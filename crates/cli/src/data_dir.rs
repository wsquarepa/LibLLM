//! Opening the main database: as a writer, with what its migrations could not do said on stderr,
//! or read-only without the writer lock.

use std::path::Path;

use adamantine_app::data_dir::{DatabaseLost, OpeningReport, SaltLost, cli_command, damage_advice};
use adamantine_app::macro_migration::MacroMigrationReport;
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
/// says on stderr what the open left out. Call [`require_not_lost`] first, before a passkey is
/// asked for. Errors with what [`head_with_the_way_back`] makes of the open's error.
pub(crate) fn open_database(data_dir: &Path, key: Option<&DerivedKey>) -> Result<Database> {
    let opened = adamantine_app::data_dir::open_database(data_dir, key)
        .map_err(|error| head_with_the_way_back(data_dir, error.into()))?;
    warn_skipped_imports(&opened.report);
    Ok(opened.database)
}

/// Opens the database of `data_dir` through a read-only connection. Errors as
/// [`Database::open_for_reading`] does, headed as [`head_with_the_way_back`] says.
pub(crate) fn open_for_reading(data_dir: &Path, key: Option<&DerivedKey>) -> Result<Database> {
    Database::open_for_reading(&data_dir.join("data.db"), key)
        .map_err(|error| head_with_the_way_back(data_dir, error.into()))
}

/// Errors with [`DatabaseLost`] when only backups of the database remain in `data_dir`, or with
/// [`SaltLost`] when their `.salt` is gone too. A writing open would start an empty one there.
pub(crate) fn require_not_lost(data_dir: &Path) -> Result<()> {
    let lost = DatabaseLost::find(data_dir)
        .with_context(|| format!("failed to inspect {}", data_dir.display()))?;
    if let Some(lost) = lost {
        return Err(lost.into());
    }
    find_lost_salt(data_dir)?.map_or(Ok(()), |lost| Err(lost.into()))
}

/// [`SaltLost::find`], with the directory named in its error.
pub(crate) fn find_lost_salt(data_dir: &Path) -> Result<Option<SaltLost>> {
    SaltLost::find(data_dir).with_context(|| format!("failed to inspect {}", data_dir.display()))
}

/// Errors as [`require_not_lost`] does, and with [`adamantine_storage::DbError::Missing`] when
/// `data_dir` has no database for another reason.
pub(crate) fn require_database(data_dir: &Path) -> Result<()> {
    require_not_lost(data_dir)?;
    Ok(Database::require_existing(&data_dir.join("data.db"))?)
}

/// `error` of opening the database of `data_dir`, under a line that names the way back from its
/// backups when the cause is a damaged database. Damage to the first page looks like a wrong
/// passkey, so the line for either says to check that first.
pub(crate) fn head_with_the_way_back(data_dir: &Path, error: anyhow::Error) -> anyhow::Error {
    match damage_advice(data_dir, error.as_ref()) {
        Some(advice) => error.context(advice.in_sentences("the desktop app")),
        None => error,
    }
}

/// Says on stderr that a backup of `data_dir` found the last full one lost, and names the check
/// that shows what is lost with it.
pub(crate) fn warn_full_backup_lost(data_dir: &Path) {
    eprintln!(
        "Warning: a new full backup was taken, because the last one cannot be read; run \
         `{} recover verify` to see which backups are lost",
        cli_command(data_dir)
    );
}

/// Names on stderr each preset file the import left on disk, each `[[regex]]` entry removed
/// from `config.toml` without being imported, and each `[macros]` entry the import renamed or
/// that was removed without being imported. Every writing open of the database can be the one
/// that did any of these, so every such open must pass its report here.
pub(crate) fn warn_skipped_imports(report: &OpeningReport) {
    warn_rejected_presets(&report.rejected_presets);
    warn_unimported_regex_rules(report.unimported_regex_rules.as_ref());
    for line in report
        .macro_migration
        .iter()
        .flat_map(MacroMigrationReport::lines)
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
/// `query_only` mode, without taking the writer lock: nothing is migrated or written. Errors as
/// [`require_database`] does, with [`adamantine_storage::DbError::SchemaOutdated`] when the
/// database has not been upgraded, and the errors of unlocking and reading it.
pub(crate) fn open_read_only(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
) -> Result<Database> {
    let data_dir = args
        .data
        .clone()
        .unwrap_or_else(adamantine_config::data_dir);
    require_database(&data_dir)?;

    let db = if args.no_encrypt {
        open_for_reading(&data_dir, None)?
    } else {
        let resolved =
            validation::resolve_database_key(sources, &data_dir, passkey, KeyUse::ReadDatabase)?;
        match resolved.database {
            Some(database) => database,
            None => open_for_reading(&data_dir, Some(&resolved.key))?,
        }
    };
    db.execute_batch("PRAGMA query_only = ON;")
        .context("failed to engage query_only mode")?;
    Ok(db)
}
