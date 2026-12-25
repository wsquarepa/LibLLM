//! Database backup recovery subcommands: list, verify, restore, rebuild-index. The work is done by
//! the backup operations of `adamantine_app`; this is their arguments, questions and output.

use std::path::Path;

use adamantine_app::backup_points::{BackupPoint, backup_points};
use adamantine_app::backup_rebuild::{Rebuild, RebuiltIndex, rebuild_backup_index};
use adamantine_app::backup_restore::{NewerDataLoss, RestoreError, restore_backup};
use adamantine_app::data_dir::cli_command;
use adamantine_app::operation_progress::OperationProgress;
use adamantine_backup::crypto::compute_kek_fingerprint;
use adamantine_backup::error::BackupError;
use adamantine_backup::index::{
    BackupIndex, KeyStatus, backup_file_ids, open_index, open_index_read_only,
};
use adamantine_backup::rekey::change_is_pending;
use adamantine_backup::verify::verify_chain_with_index;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::{error_chain, format_size};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use clap::CommandFactory;
use zeroize::Zeroizing;

use crate::cli::RecoverCommand;
use crate::interactive::{DefaultAnswer, ask};
use crate::time::format_relative;
use crate::validation;

pub fn run(
    data_dir: &Path,
    keys: Option<&KeySet>,
    command: Option<&RecoverCommand>,
    archived_passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
) -> Result<()> {
    // A passkey that does not open the database is refused in our own words.
    adamantine_storage::db::suppress_sqlcipher_log();
    let interactive = crate::interactive::is_interactive();
    let subcommand = match command {
        Some(RecoverCommand::List) => "list",
        Some(RecoverCommand::Verify { .. }) => "verify",
        Some(RecoverCommand::Restore { .. }) => "restore",
        Some(RecoverCommand::RebuildIndex) => "rebuild_index",
        None if interactive => "interactive",
        None => "help",
    };
    tracing::info!(phase = "start", subcommand = subcommand, data_dir = %data_dir.display(), has_passkey = keys.is_some(), interactive = interactive, "recover.run");
    let recovery = Recovery {
        data_dir,
        keys,
        askpass_program,
    };
    match command {
        Some(RecoverCommand::List) => recovery.list(),
        Some(RecoverCommand::Verify { full, .. }) => {
            let (index, change_pending) = recovery.open_read_only()?;
            if change_pending? {
                return Err(needs_maintenance(data_dir, "a passkey change is pending"));
            }
            recovery.verify(&index, archived_passkey, *full)
        }
        Some(RecoverCommand::Restore {
            id,
            yes,
            discard_newer_data,
            ..
        }) => {
            let newer_data_loss = if *discard_newer_data {
                NewerDataLoss::Accept
            } else {
                NewerDataLoss::Refuse
            };
            let point = recovery
                .points()?
                .into_iter()
                .find(|point| point.id == *id)
                .with_context(|| format!("backup id not found: {id}"))?;
            print_restore_target(&point);
            if !*yes && !ask("Continue?", DefaultAnswer::No)? {
                println!("Aborted.");
                tracing::info!(
                    phase = "aborted",
                    id = id,
                    result = "skipped",
                    "recover.restore"
                );
                return Ok(());
            }
            recovery.restore(&point, archived_passkey, newer_data_loss)
        }
        Some(RecoverCommand::RebuildIndex) => recovery.rebuild_index(),
        None if interactive => recovery.menu(),
        None => print_recover_help(),
    }
}

fn print_recover_help() -> Result<()> {
    let mut root = crate::cli::Args::command();
    let recover_cmd = root
        .find_subcommand_mut("recover")
        .context("clap schema missing `recover` subcommand")?;
    recover_cmd
        .print_long_help()
        .context("failed to print help")?;
    Ok(())
}

/// The data directory a `recover` command works on, with its keys, or `None` for a plaintext one.
struct Recovery<'a> {
    data_dir: &'a Path,
    keys: Option<&'a KeySet>,
    /// Asked for the passkey of an archived chain that no argument gives.
    askpass_program: Option<&'a Path>,
}

impl Recovery<'_> {
    fn menu(&self) -> Result<()> {
        tracing::debug!(phase = "start", "recover.interactive");
        const ITEMS: &[&str] = &[
            "Restore from backup",
            "Verify backups",
            "Verify backups (full content check)",
            "Rebuild backup index",
            "Quit",
        ];

        loop {
            let choice = crate::interactive::select("What would you like to do?", ITEMS)?;
            let Some(index) = choice else {
                tracing::debug!(phase = "exit", reason = "cancelled", "recover.interactive");
                return Ok(());
            };

            tracing::debug!(
                phase = "action_selected",
                action = ITEMS[index],
                "recover.interactive"
            );

            let outcome = match index {
                0 => self.restore_from_menu(),
                1 | 2 => self
                    .open_for_writing()
                    .and_then(|index_file| self.verify(&index_file, None, index == 2)),
                3 => self.rebuild_index(),
                4 => {
                    tracing::debug!(phase = "exit", reason = "quit", "recover.interactive");
                    return Ok(());
                }
                _ => unreachable!("select returned an out-of-range index"),
            };
            if let Err(err) = outcome {
                eprintln!("error: {err:#}");
            }

            println!();
        }
    }

    fn restore_from_menu(&self) -> Result<()> {
        let mut points = self.points()?;
        if points.is_empty() {
            println!("No backup points found.");
            return Ok(());
        }
        let now = Utc::now();
        let rows: Vec<String> = points
            .iter()
            .map(|point| menu_row(point, now, self.keys.is_some()))
            .collect();
        let chosen = crate::interactive::arrow_select("Select a backup to restore", &rows, 0)?;
        let Some(chosen) = chosen else {
            return Ok(());
        };
        let point = points.swap_remove(chosen);

        print_menu_choice(&point);
        let prompt = format!(
            "Restore to '{}'? This overwrites the live database.",
            point.id
        );
        let Some(true) = crate::interactive::confirm(&prompt, false)? else {
            println!("Cancelled.");
            return Ok(());
        };
        self.restore(&point, None, NewerDataLoss::Refuse)
    }

    /// Restores `point`, which the user has agreed to, with `archived_passkey` or the one asked
    /// for when its chain is archived.
    fn restore(
        &self,
        point: &BackupPoint,
        archived_passkey: Option<Zeroizing<String>>,
        newer_data_loss: NewerDataLoss,
    ) -> Result<()> {
        let archived_keys = if point.key_status.is_archived() {
            self.archived_keys(archived_passkey)?
        } else {
            None
        };
        adamantine_core::timed_result!(describe = crate::anyhow_chain;
            tracing::Level::INFO,
            "recover.restore",
            id = point.id.as_str(),
            entry_type = lowercase_kind(point),
            plaintext_size = point.plaintext_size,
            stored_size = point.stored_size,
            encrypted = point.encrypted ;
            {
                restore_backup(
                    self.data_dir,
                    &point.id,
                    self.keys,
                    archived_keys.as_ref(),
                    newer_data_loss,
                )
                .map_err(|error| restore_failure(error, self.data_dir, &point.id))
            }
        )?;
        println!("Restore to '{}' completed successfully.", point.id);
        Ok(())
    }

    fn list(&self) -> Result<()> {
        let (index, change_pending) = self.open_read_only()?;
        match change_pending {
            Ok(false) => {}
            Ok(true) => eprintln!(
                "Warning: a passkey change has not finished, so these backups may open with the \
                 old passkey or the new one, whatever their status says. `{} recover restore \
                 <id>` first tries to settle the change, with the passkey that opens the \
                 database, or with either one when the database is gone, and says why when it \
                 cannot.",
                cli_command(self.data_dir)
            ),
            Err(unsettled) => eprintln!("Warning: {}", error_chain(&unsettled)),
        }
        let points = self.newest_first(&index);
        tracing::info!(result = "ok", entry_count = points.len(), "recover.list");

        if points.is_empty() {
            println!("No backup points found.");
            return Ok(());
        }

        println!(
            "{:<20} {:<6} {:<12} {:<12} {:<10} {:<26} Status",
            "ID", "Type", "Plain Size", "Stored Size", "Encrypted", "Created"
        );
        println!("{}", "-".repeat(100));
        for point in &points {
            println!(
                "{:<20} {} {:<12} {:<12} {:<10} {:<26} {}",
                point.id,
                lowercase_kind(point),
                plain_size(point),
                point.size_label(),
                if point.encrypted { "yes" } else { "no" },
                point.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
                status(&point.key_status),
            );
        }
        Ok(())
    }

    fn verify(
        &self,
        index: &BackupIndex,
        archived_passkey: Option<Zeroizing<String>>,
        full: bool,
    ) -> Result<()> {
        let needs_archived_keys = full
            && self
                .newest_first(index)
                .iter()
                .any(|point| point.key_status.is_archived());
        let archived_keys = if needs_archived_keys {
            self.archived_keys(archived_passkey)?
        } else {
            None
        };
        let result = adamantine_core::timed_result!(
            tracing::Level::INFO,
            "recover.verify",
            full = full ;
            {
                verify_chain_with_index(
                    &self.data_dir.join("backups"),
                    index,
                    self.keys,
                    archived_keys.as_ref(),
                    full,
                )
            }
        )?;
        tracing::info!(
            phase = "summary",
            checked_count = result.checked_count,
            error_count = result.errors.len(),
            result = if result.errors.is_empty() {
                "ok"
            } else {
                "error"
            },
            "recover.verify"
        );

        println!("Checked {} backup(s).", result.checked_count);

        if result.errors.is_empty() {
            println!("All checks passed.");
            Ok(())
        } else {
            for error in &result.errors {
                eprintln!("error: {error}");
            }
            bail!("verification failed with {} error(s)", result.errors.len());
        }
    }

    fn rebuild_index(&self) -> Result<()> {
        adamantine_core::timed_result!(describe = crate::anyhow_chain; tracing::Level::INFO, "recover.rebuild_index", ; {
            let backups_dir = self.data_dir.join("backups");
            if !backups_dir.exists() {
                bail!("backups directory does not exist: {}", backups_dir.display());
            }
            let rebuilt = match rebuild_backup_index(
                self.data_dir,
                self.keys,
                &OperationProgress::default(),
            )? {
                Rebuild::Ready(rebuilt) => rebuilt,
                Rebuild::Cancelled(report) => bail!(report.summary()),
            };
            for warning in rebuilt.warnings() {
                eprintln!("Warning: {warning}");
            }
            if let Some(unreadable) = rebuilt.unreadable() {
                eprintln!("Warning: {}", error_chain(unreadable));
            }
            if rebuilt.needs_confirming() {
                let interactive = crate::interactive::is_interactive();
                if !interactive || !confirm_replacing(&rebuilt)? {
                    let copy = rebuilt.copy_old()?;
                    let refusal = refuse_replacing(&rebuilt, copy.as_deref());
                    return Err(if interactive {
                        anyhow::anyhow!(refusal)
                    } else {
                        anyhow::anyhow!(
                            "{refusal}; to replace it anyway, run `{} recover rebuild-index` in a \
                             terminal, where it asks first",
                            cli_command(self.data_dir)
                        )
                    });
                }
            }
            let points = rebuilt.points();
            let report = rebuilt.save()?;
            tracing::info!(
                phase = "summary",
                file_count = points,
                copied_aside = report.copy.is_some(),
                "recover.rebuild_index"
            );
            println!("{}", report.summary());
            Ok(())
        })
    }

    /// The backup points, newest first, after the maintenance only a writing open does.
    fn points(&self) -> Result<Vec<BackupPoint>> {
        Ok(self.newest_first(&self.open_for_writing()?))
    }

    fn newest_first(&self, index: &BackupIndex) -> Vec<BackupPoint> {
        let current = self
            .keys
            .map(|keys| compute_kek_fingerprint(keys.backup_key()));
        let mut points = backup_points(index, current.as_deref());
        points.reverse();
        points
    }

    fn open_for_writing(&self) -> Result<BackupIndex> {
        let opened = open_index(&self.data_dir.join("backups/index.json"), self.keys);
        require_listed_backups(self.data_dir, opened)
    }

    /// Opens the backup index without writing it, for `list` and `verify`, and says whether a
    /// passkey change is pending, or why that cannot be told, which `list` shows the points with.
    ///
    /// Errors with [`needs_maintenance`] when the index format is older than this build, which
    /// only a writing open migrates, and otherwise as [`require_listed_backups`] does.
    fn open_read_only(&self) -> Result<(BackupIndex, Result<bool, BackupError>)> {
        let backups_dir = self.data_dir.join("backups");
        // Before the index, so that one read in the middle of a change the app is making counts
        // as such.
        let change_pending = change_is_pending(&backups_dir);
        match open_index_read_only(&backups_dir.join("index.json")) {
            Err(outdated @ BackupError::IndexOutdated { .. }) => {
                Err(needs_maintenance(self.data_dir, &error_chain(&outdated)))
            }
            opened => Ok((
                require_listed_backups(self.data_dir, opened)?,
                change_pending,
            )),
        }
    }

    /// The keys of an archived chain, from `passkey` or the one the user is asked for, or `None`
    /// when there is nobody to ask, or no salt to derive them with, which deriving would replace
    /// with a new one. Errors for an empty passkey.
    fn archived_keys(&self, passkey: Option<Zeroizing<String>>) -> Result<Option<KeySet>> {
        if !self.data_dir.join(".salt").exists() {
            return Ok(None);
        }
        let interactive = crate::interactive::is_interactive();
        let passkey = match passkey {
            Some(passkey) => passkey,
            None if self.askpass_program.is_some() || interactive => validation::read_passkey(
                validation::PasskeyKind::Archived,
                self.askpass_program,
                interactive,
            )?,
            None => return Ok(None),
        };
        if passkey.is_empty() {
            bail!("no passkey provided");
        }
        Ok(Some(validation::derive_keys(self.data_dir, passkey)?))
    }
}

/// What the user is told when the restore of the backup `id` to `data_dir` fails. A refusal to
/// discard newer data names the command that gets past it.
fn restore_failure(error: RestoreError, data_dir: &Path, id: &str) -> anyhow::Error {
    match error {
        refused @ (RestoreError::WouldDiscardNewerData { .. }
        | RestoreError::LiveDataUnreadable { .. }) => anyhow::anyhow!(
            "{}; to restore it anyway, run `{} recover restore {id} --discard-newer-data`",
            error_chain(&refused),
            cli_command(data_dir)
        ),
        failure => failure.into(),
    }
}

/// `opened`, the index of `data_dir`, or a refusal that names `rebuild-index` when the index is
/// missing, unreadable or empty while there are backup files it should list. When the index is empty
/// because a rebuild could use none of the files, that is said on stderr instead. An index of an
/// older format that could not be updated is refused under a line that names `rebuild-index` too,
/// which leaves out the files that stop the update.
pub(crate) fn require_listed_backups(
    data_dir: &Path,
    opened: Result<BackupIndex, BackupError>,
) -> Result<BackupIndex> {
    let unusable = match &opened {
        Ok(index) if index.entries.is_empty() => index.unusable.as_slice(),
        Err(error) if error.is_unreadable_index() => &[],
        Err(BackupError::Migration { .. }) => {
            return opened.with_context(|| {
                format!(
                    "the backup index could not be updated; check the passkey, and if it is right, \
                     run `{} recover rebuild-index`, then run this again",
                    cli_command(data_dir)
                )
            });
        }
        _ => return Ok(opened?),
    };
    let backups_dir = data_dir.join("backups");
    let files = backup_file_ids(&backups_dir)
        .with_context(|| format!("failed to look for backups in {}", backups_dir.display()))?;
    if files.iter().any(|id| !unusable.contains(id)) {
        let refusal = format!(
            "there are backups in {}, but the backup index does not list them; run `{} recover \
             rebuild-index`, then run this again",
            backups_dir.display(),
            cli_command(data_dir)
        );
        return Err(match opened {
            Ok(_) => anyhow::anyhow!(refusal),
            Err(error) => anyhow::Error::new(error).context(refusal),
        });
    }
    if !files.is_empty() {
        eprintln!(
            "Warning: the last rebuild of the backup index could use none of the {} backup file(s) \
             in {}. If they need another passkey or you have put good copies back, run `{} recover \
             rebuild-index` again.",
            files.len(),
            backups_dir.display(),
            cli_command(data_dir)
        );
    }
    Ok(opened?)
}

/// The refusal of an index that only a writing open can bring up to date, which the app runs
/// after unlock and `rebuild-index` without one. `reason` goes to the log.
fn needs_maintenance(data_dir: &Path, reason: &str) -> anyhow::Error {
    tracing::warn!(reason = reason, "recover.maintenance_refused");
    anyhow::anyhow!(
        "The backup index needs maintenance; unlock this data directory in Adamantine Chat or, if \
         it does not open, run `{} recover rebuild-index`, then run this again",
        cli_command(data_dir)
    )
}

/// Asks whether to replace the index with `rebuilt`, which needs confirming.
fn confirm_replacing(rebuilt: &RebuiltIndex) -> Result<bool> {
    let question = if rebuilt.loses_known_points() {
        format!(
            "The index lists {} backup points, and the rebuild found {}. Replace the index anyway?",
            rebuilt.previous_points().unwrap_or_default(),
            rebuilt.points()
        )
    } else {
        "No backup file could be used. Replace the index with an empty one, so that new backups \
         can be taken?"
            .to_owned()
    };
    Ok(crate::interactive::confirm(&question, false)?.unwrap_or(false))
}

/// The refusal to save `rebuilt`, which was not confirmed. `copy` is where the old index was
/// copied, if there was one.
fn refuse_replacing(rebuilt: &RebuiltIndex, copy: Option<&Path>) -> String {
    let previous = rebuilt.previous_points();
    let points = rebuilt.points();
    tracing::warn!(
        phase = "refused",
        existing_count = ?previous,
        rebuilt_count = points,
        "recover.rebuild_index"
    );
    let refusal = if rebuilt.loses_known_points() {
        format!(
            "the index was not changed: it lists {} backup points, and the rebuild found {points}",
            previous.unwrap_or_default()
        )
    } else {
        "the index was not changed: no backup file could be used".to_owned()
    };
    match copy {
        Some(copy) => format!("{refusal}; a copy of it was saved to {}", copy.display()),
        None => refusal,
    }
}

fn print_restore_target(point: &BackupPoint) {
    println!("Restore target:");
    println!("  ID:          {}", point.id);
    println!("  Type:        {}", lowercase_kind(point));
    println!("  Plain size:  {}", plain_size(point));
    println!(
        "  Created:     {}",
        point.created_at.format("%Y-%m-%d %H:%M:%S UTC")
    );
    println!("  Status:      {}", status(&point.key_status));
}

/// The line of `point` in the menu's list of backups, with what opens it in an `encrypted`
/// directory.
fn menu_row(point: &BackupPoint, now: DateTime<Utc>, encrypted: bool) -> String {
    let row = format!(
        "{}  {:<7}  {:>8}",
        format_relative(now, point.created_at),
        point.kind_label(),
        plain_size(point)
    );
    if encrypted {
        format!("{row}  {}", point.key_status_label())
    } else {
        row
    }
}

fn print_menu_choice(point: &BackupPoint) {
    println!();
    println!("Backup ID:        {}", point.id);
    println!("Full backup:      {}", point.chain_root);
    println!("Type:             {}", point.kind_label());
    println!("Plaintext size:   {}", plain_size(point));
    println!("Stored size:      {}", point.size_label());
    println!(
        "Created at (UTC): {}",
        point.created_at.format("%Y-%m-%d %H:%M:%S")
    );
    println!("Status:           {}", point.key_status_label());
    println!();
}

/// The Status column of `list` and the Status line of `restore <id>`.
fn status(key: &KeyStatus) -> String {
    match key {
        KeyStatus::Current => "current".to_owned(),
        KeyStatus::Archived(fp) => format!("archived {fp}"),
        KeyStatus::ArchivedUnknown => "archived unknown".to_owned(),
        KeyStatus::Unencrypted => "n/a".to_owned(),
        KeyStatus::BaseMissing => "base missing".to_owned(),
    }
}

fn lowercase_kind(point: &BackupPoint) -> &'static str {
    if point.is_base { "base" } else { "diff" }
}

fn plain_size(point: &BackupPoint) -> String {
    point
        .plaintext_size
        .map_or_else(|| "unknown".to_owned(), format_size)
}

#[cfg(test)]
mod tests {
    use adamantine_app::backup_restore::PredatedRows;
    use adamantine_storage::DbError;

    use super::*;

    fn unreadable() -> DbError {
        DbError::SystemTimeBeforeEpoch
    }

    #[test]
    fn a_menu_row_names_the_passkey_of_a_point_only_in_an_encrypted_directory() {
        let now = Utc::now();
        let point = BackupPoint {
            id: "the-id".to_owned(),
            created_at: now - chrono::TimeDelta::hours(3),
            is_base: false,
            chain_root: "the-base".to_owned(),
            plaintext_size: Some(2048),
            stored_size: 100,
            encrypted: true,
            key_status: KeyStatus::Archived("1a2b3c4d5e6f".to_owned()),
        };
        let words = |encrypted| {
            let row = menu_row(&point, now, encrypted);
            row.split_whitespace().collect::<Vec<_>>().join(" ")
        };

        assert_eq!(words(false), "3h ago Changes 2.0 KB");
        assert_eq!(
            words(true),
            "3h ago Changes 2.0 KB Earlier passkey (1a2b3c4d)"
        );
    }

    #[test]
    fn a_refusal_to_discard_newer_data_names_the_command_that_accepts_the_loss() {
        for refusal in [
            RestoreError::WouldDiscardNewerData {
                predated: vec![PredatedRows {
                    label: "sampling presets",
                    count: 3,
                }],
            },
            RestoreError::LiveDataUnreadable {
                labels: vec!["sampling presets"],
                source: unreadable(),
            },
        ] {
            let directory = Path::new("chats");

            let message = restore_failure(refusal, directory, "the-id").to_string();

            let hint = format!(
                "to restore it anyway, run `{} recover restore the-id --discard-newer-data`",
                cli_command(directory)
            );
            assert!(message.ends_with(&hint), "{message}");
        }
    }

    #[test]
    fn a_failure_that_is_not_about_discarding_newer_data_does_not_offer_to_discard_it() {
        let io_error = || std::io::Error::other("disk full");
        for failure in [
            RestoreError::NewerBackup { found: 99 },
            RestoreError::BackupVersion(unreadable()),
            RestoreError::FindLiveDatabase(io_error()),
            RestoreError::StageFreshDatabase(io_error()),
            RestoreError::FreshDatabase(unreadable()),
        ] {
            let expected = failure.to_string();

            let message = restore_failure(failure, Path::new("chats"), "the-id").to_string();

            assert_eq!(message, expected);
        }
    }
}
