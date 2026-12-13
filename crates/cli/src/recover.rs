//! Database backup recovery subcommands: list, verify, restore, rebuild-index.

use std::io::{self, Write};
use std::path::Path;

use adamantine_app::backup_restore::{NewerDataLoss, RestoreError, restore_backup};
use adamantine_app::data_dir::cli_command;
use adamantine_core::crypto::KeySet;
use anyhow::{Context, Result, bail};
use clap::CommandFactory;
use zeroize::Zeroizing;

use adamantine_backup::error::BackupError;
use adamantine_backup::index::{
    BackupEntry, BackupIndex, BackupType, KeyStatus, backup_file_ids, chain_root, key_status,
    known_plaintext_size, load_index, open_index, open_index_read_only,
};
use adamantine_backup::rekey::{PasskeyChange, passkey_change};
use adamantine_backup::snapshot::rebuild_index;
use adamantine_backup::verify::verify_chain_with_index;
use adamantine_core::text::{error_chain, format_size};

use crate::cli::RecoverCommand;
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
    match command {
        Some(RecoverCommand::List) => cmd_list(data_dir, keys),
        Some(RecoverCommand::Verify { full, .. }) => {
            let (index, change) = open_read_only_recover_index(data_dir)?;
            if change == PasskeyChange::Pending {
                return Err(needs_maintenance(data_dir));
            }
            cmd_verify(
                data_dir,
                &index,
                keys,
                archived_passkey,
                askpass_program,
                *full,
            )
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
            cmd_restore(
                data_dir,
                keys,
                id,
                *yes,
                newer_data_loss,
                archived_passkey,
                askpass_program,
            )
        }
        Some(RecoverCommand::RebuildIndex) => cmd_rebuild_index(data_dir, keys, interactive),
        None if interactive => run_interactive_menu(data_dir, keys, askpass_program),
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

fn run_interactive_menu(
    data_dir: &Path,
    keys: Option<&KeySet>,
    askpass_program: Option<&Path>,
) -> Result<()> {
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

        match index {
            0 => {
                if let Err(err) = interactive_restore(data_dir, keys, askpass_program) {
                    eprintln!("error: {err:#}");
                }
            }
            1 | 2 => {
                if let Err(err) = interactive_verify(data_dir, keys, askpass_program, index == 2) {
                    eprintln!("error: {err:#}");
                }
            }
            3 => {
                if let Err(err) = cmd_rebuild_index(data_dir, keys, true) {
                    eprintln!("error: {err:#}");
                }
            }
            4 => {
                tracing::debug!(phase = "exit", reason = "quit", "recover.interactive");
                return Ok(());
            }
            _ => unreachable!("select returned an out-of-range index"),
        }

        println!();
    }
}

fn interactive_restore(
    data_dir: &Path,
    keys: Option<&KeySet>,
    askpass_program: Option<&Path>,
) -> Result<()> {
    let index_path = data_dir.join("backups").join("index.json");
    let backup_key = adamantine_backup::crypto::resolve_backup_key(keys);
    let index = require_listed_backups(data_dir, open_index(&index_path, keys))?;

    if index.entries.is_empty() {
        println!("No backup points found.");
        return Ok(());
    }

    let now = chrono::Utc::now();
    let current_fp = backup_key.map(adamantine_backup::crypto::compute_kek_fingerprint);

    let display_order: Vec<usize> = (0..index.entries.len()).rev().collect();
    let rows: Vec<String> = display_order
        .iter()
        .map(|&i| {
            let entry = &index.entries[i];
            let time_col = format_relative(now, entry.created_at);
            let type_col = match entry.entry_type {
                adamantine_backup::index::BackupType::Base => "Base",
                adamantine_backup::index::BackupType::Diff => "Diff",
            };
            let root = chain_root(&index, entry);
            let size_col = format!("{:>8}", plain_size(root, entry));
            let status_col = if backup_key.is_none() {
                String::new()
            } else {
                match key_status(root, current_fp.as_deref()) {
                    KeyStatus::Current => "current".to_string(),
                    KeyStatus::Archived(fp) => {
                        format!("archived  fp:{}", &fp[..8.min(fp.len())])
                    }
                    KeyStatus::ArchivedUnknown | KeyStatus::Unencrypted => {
                        "archived  fp:unknown".to_string()
                    }
                    KeyStatus::BaseMissing => "base missing".to_string(),
                }
            };
            if status_col.is_empty() {
                format!("{time_col}  {type_col}  {size_col}")
            } else {
                format!("{time_col}  {type_col}  {size_col}  {status_col}")
            }
        })
        .collect();

    let chosen = crate::interactive::arrow_select("Select a backup to restore", &rows, 0)?;
    let Some(chosen) = chosen else {
        return Ok(());
    };

    let entry = &index.entries[display_order[chosen]];
    let root = chain_root(&index, entry);
    let status = key_status(root, current_fp.as_deref());
    let status_detail = match &status {
        KeyStatus::Current => "current passkey".to_string(),
        KeyStatus::Archived(fp) => format!("archived, passkey fingerprint: {fp}"),
        KeyStatus::ArchivedUnknown => "archived, fingerprint unknown".to_string(),
        KeyStatus::Unencrypted => "unencrypted chain".to_string(),
        KeyStatus::BaseMissing => "base missing, key unknown".to_string(),
    };

    println!();
    println!("Backup ID:        {}", entry.id);
    println!("Chain root:       {}", root.id);
    println!("Type:             {:?}", entry.entry_type);
    println!("Plaintext size:   {}", plain_size(root, entry));
    println!("Stored size:      {}", format_size(entry.stored_size));
    println!(
        "Created at (UTC): {}",
        entry.created_at.format("%Y-%m-%d %H:%M:%S")
    );
    println!("Status:           {status_detail}");
    println!();

    let prompt = format!(
        "Restore to '{}'? This overwrites the live database.",
        entry.id
    );
    let Some(true) = crate::interactive::confirm(&prompt, false)? else {
        println!("Cancelled.");
        return Ok(());
    };

    let archived_keys = match status {
        KeyStatus::Archived(_) | KeyStatus::ArchivedUnknown => {
            resolve_archived_keys(data_dir, None, askpass_program)?
        }
        _ => None,
    };
    let entry_type_str = entry.entry_type.to_string();
    adamantine_core::timed_result!(describe = crate::anyhow_chain;
        tracing::Level::INFO,
        "recover.restore",
        id = entry.id.as_str(),
        entry_type = entry_type_str.as_str(),
        plaintext_size = entry.plaintext_size,
        stored_size = entry.stored_size,
        encrypted = entry.encrypted,
        source = "interactive" ;
        {
            restore(data_dir, &entry.id, keys, archived_keys.as_ref(), NewerDataLoss::Refuse)
        }
    )?;

    println!("Restore to '{}' completed successfully.", entry.id);
    Ok(())
}

/// [`restore_backup`], with the command that gets past a refusal to discard newer data.
fn restore(
    data_dir: &Path,
    id: &str,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    newer_data_loss: NewerDataLoss,
) -> Result<()> {
    restore_backup(data_dir, id, keys, archived_keys, newer_data_loss)
        .map_err(|error| restore_failure(error, data_dir, id))
}

/// What the user is told when the restore of the backup `id` to `data_dir` fails.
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
/// missing, unreadable or empty while there are backup files it should list.
fn require_listed_backups(
    data_dir: &Path,
    opened: Result<BackupIndex, BackupError>,
) -> Result<BackupIndex> {
    let lists_nothing = match &opened {
        Ok(index) => index.entries.is_empty(),
        Err(error) => error.is_unreadable_index(),
    };
    let backups_dir = data_dir.join("backups");
    if lists_nothing
        && !backup_file_ids(&backups_dir)
            .with_context(|| format!("failed to look for backups in {}", backups_dir.display()))?
            .is_empty()
    {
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
    Ok(opened?)
}

/// Opens the backup index without writing it, for `list` and `verify`.
///
/// Errors with [`needs_maintenance`] when the index format is older than this build, which only a
/// writing open migrates, and otherwise as [`require_listed_backups`] does.
fn open_read_only_recover_index(data_dir: &Path) -> Result<(BackupIndex, PasskeyChange)> {
    let backups_dir = data_dir.join("backups");
    // Before the index, so that one read in the middle of a change the app is making counts as such.
    let change = passkey_change(&backups_dir)?;
    match open_index_read_only(&backups_dir.join("index.json")) {
        Err(outdated @ BackupError::IndexOutdated { .. }) => {
            tracing::warn!(error = %error_chain(&outdated), "recover.maintenance_refused");
            Err(needs_maintenance(data_dir))
        }
        opened => Ok((require_listed_backups(data_dir, opened)?, change)),
    }
}

/// The refusal of an index that only a writing open can bring up to date, which the app runs
/// after unlock and `rebuild-index` without one.
fn needs_maintenance(data_dir: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "The backup index needs maintenance; unlock this data directory in Adamantine Chat or, if \
         it does not open, run `{} recover rebuild-index`, then run this again",
        cli_command(data_dir)
    )
}

/// The size of the database `entry` restores to, or "unknown" for a point Rebuild index could
/// not read.
fn plain_size(root: &BackupEntry, entry: &BackupEntry) -> String {
    known_plaintext_size(root, entry).map_or_else(|| "unknown".to_owned(), format_size)
}

fn cmd_list(data_dir: &Path, keys: Option<&KeySet>) -> Result<()> {
    let (index, change) = open_read_only_recover_index(data_dir)?;
    if change == PasskeyChange::Pending {
        eprintln!(
            "Warning: a passkey change has not finished, so these backups may open with the old \
             passkey or the new one, whatever their status says. `{} recover restore <id>` first \
             settles the change, with the passkey that opens the database, or with either one \
             when the database is gone.",
            cli_command(data_dir)
        );
    }
    let kek = adamantine_backup::crypto::resolve_backup_key(keys);
    tracing::info!(
        result = "ok",
        entry_count = index.entries.len(),
        "recover.list"
    );

    if index.entries.is_empty() {
        println!("No backup points found.");
        return Ok(());
    }

    let current_fp = kek.map(adamantine_backup::crypto::compute_kek_fingerprint);

    println!(
        "{:<20} {:<6} {:<12} {:<12} {:<10} {:<26} Status",
        "ID", "Type", "Plain Size", "Stored Size", "Encrypted", "Created"
    );
    println!("{}", "-".repeat(100));

    for entry in index.entries.iter().rev() {
        let root = chain_root(&index, entry);
        let status = match key_status(root, current_fp.as_deref()) {
            KeyStatus::Current => "current".to_string(),
            KeyStatus::Archived(fp) => format!("archived {fp}"),
            KeyStatus::ArchivedUnknown => "archived unknown".to_string(),
            KeyStatus::Unencrypted => "n/a".to_string(),
            KeyStatus::BaseMissing => "base missing".to_string(),
        };
        println!(
            "{:<20} {:<6} {:<12} {:<12} {:<10} {:<26} {}",
            entry.id,
            entry.entry_type,
            plain_size(root, entry),
            format_size(entry.stored_size),
            if entry.encrypted { "yes" } else { "no" },
            entry.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
            status,
        );
    }

    Ok(())
}

fn interactive_verify(
    data_dir: &Path,
    keys: Option<&KeySet>,
    askpass_program: Option<&Path>,
    full: bool,
) -> Result<()> {
    let index = require_listed_backups(
        data_dir,
        open_index(&data_dir.join("backups/index.json"), keys),
    )?;
    cmd_verify(data_dir, &index, keys, None, askpass_program, full)
}

fn cmd_verify(
    data_dir: &Path,
    index: &BackupIndex,
    keys: Option<&KeySet>,
    archived_passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
    full: bool,
) -> Result<()> {
    let archived_keys = if full && needs_archived_keys(index, keys) {
        resolve_archived_keys(data_dir, archived_passkey, askpass_program)?
    } else {
        drop(archived_passkey);
        None
    };
    let result = adamantine_core::timed_result!(
        tracing::Level::INFO,
        "recover.verify",
        full = full ;
        { verify_chain_with_index(&data_dir.join("backups"), index, keys, archived_keys.as_ref(), full) }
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

fn cmd_restore(
    data_dir: &Path,
    keys: Option<&KeySet>,
    id: &str,
    yes: bool,
    newer_data_loss: NewerDataLoss,
    archived_passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
) -> Result<()> {
    let index_path = data_dir.join("backups").join("index.json");
    let kek = adamantine_backup::crypto::resolve_backup_key(keys);
    let index = require_listed_backups(data_dir, open_index(&index_path, keys))?;

    let entry = index
        .find_entry(id)
        .with_context(|| format!("backup id not found: {id}"))?;

    let current_fp = kek.map(adamantine_backup::crypto::compute_kek_fingerprint);
    let root = chain_root(&index, entry);
    let status = match key_status(root, current_fp.as_deref()) {
        KeyStatus::Current => "current".to_string(),
        KeyStatus::Archived(fp) => format!("archived {fp}"),
        KeyStatus::ArchivedUnknown => "archived unknown".to_string(),
        KeyStatus::Unencrypted => "n/a".to_string(),
        KeyStatus::BaseMissing => "base missing".to_string(),
    };

    println!("Restore target:");
    println!("  ID:          {}", entry.id);
    println!("  Type:        {}", entry.entry_type);
    println!("  Plain size:  {}", plain_size(root, entry));
    println!(
        "  Created:     {}",
        entry.created_at.format("%Y-%m-%d %H:%M:%S UTC")
    );
    println!("  Status:      {status}");

    if !yes {
        print!("Continue? [y/N] ");
        io::stdout().flush().context("failed to flush stdout")?;

        let mut input = String::new();
        io::stdin()
            .read_line(&mut input)
            .context("failed to read confirmation")?;

        if input.trim().to_lowercase() != "y" {
            println!("Aborted.");
            tracing::info!(
                phase = "aborted",
                id = id,
                result = "skipped",
                "recover.restore"
            );
            return Ok(());
        }
    }

    let archived_keys = match key_status(root, current_fp.as_deref()) {
        KeyStatus::Archived(_) | KeyStatus::ArchivedUnknown => {
            resolve_archived_keys(data_dir, archived_passkey, askpass_program)?
        }
        _ => {
            drop(archived_passkey);
            None
        }
    };
    let entry_type_str = entry.entry_type.to_string();
    adamantine_core::timed_result!(describe = crate::anyhow_chain;
        tracing::Level::INFO,
        "recover.restore",
        id = id,
        entry_type = entry_type_str.as_str(),
        plaintext_size = entry.plaintext_size,
        stored_size = entry.stored_size,
        encrypted = entry.encrypted ;
        { restore(data_dir, id, keys, archived_keys.as_ref(), newer_data_loss)}
    )?;
    println!("Restore to '{id}' completed successfully.");
    Ok(())
}

fn cmd_rebuild_index(data_dir: &Path, keys: Option<&KeySet>, interactive: bool) -> Result<()> {
    adamantine_core::timed_result!(describe = crate::anyhow_chain; tracing::Level::INFO, "recover.rebuild_index", ; {
        let backups_dir = data_dir.join("backups");

        if !backups_dir.exists() {
            bail!("backups directory does not exist: {}", backups_dir.display());
        }

        let (rebuilt, warnings) = adamantine_core::timed_result!(
            tracing::Level::INFO,
            "recover.resolve_backup_index",
            has_passkey = keys.is_some() ;
            { rebuild_index(&backups_dir, keys) }
        )?;

        for warning in &warnings {
            let safe = adamantine_core::text::strip_terminal_controls(warning);
            eprintln!("Warning: {safe}");
        }

        let base_count = rebuilt
            .entries
            .iter()
            .filter(|e| matches!(e.entry_type, BackupType::Base))
            .count();
        let diff_count = rebuilt
            .entries
            .iter()
            .filter(|e| matches!(e.entry_type, BackupType::Diff))
            .count();
        let encrypted_any = rebuilt.entries.iter().any(|e| e.encrypted);
        tracing::info!(
            phase = "summary",
            file_count = rebuilt.entries.len(),
            base_count = base_count,
            diff_count = diff_count,
            encrypted = encrypted_any,
            "recover.rebuild_index"
        );
        let index_path = backups_dir.join("index.json");
        if index_path.exists() {
            let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S.%3fZ");
            let backup_path = backups_dir.join(format!("index.json.{stamp}.bak"));
            std::fs::copy(&index_path, &backup_path).with_context(|| {
                format!("failed to back up existing index to {}", backup_path.display())
            })?;
            tracing::info!(
                phase = "backup",
                backup_path = %backup_path.display(),
                "recover.rebuild_index"
            );

            let existing_count = match load_index(&index_path) {
                Ok(existing) => existing.entries.len(),
                Err(error) if error.is_unreadable_index() => {
                    eprintln!("Warning: {}", error_chain(&error));
                    0
                }
                Err(error) => return Err(error.into()),
            };
            if rebuilt.entries.len() < existing_count {
                let proceed = if interactive {
                    crate::interactive::confirm(
                        &format!(
                            "Existing index has {} entries; rebuild found {}. Replace anyway?",
                            existing_count,
                            rebuilt.entries.len()
                        ),
                        false,
                    )?
                    .unwrap_or(false)
                } else {
                    false
                };
                if !proceed {
                    tracing::warn!(
                        phase = "refused",
                        existing_count = existing_count,
                        rebuilt_count = rebuilt.entries.len(),
                        "recover.rebuild_index"
                    );
                    bail!(
                        "refusing to overwrite index ({} entries) with fewer ({}); a backup was saved to {}",
                        existing_count,
                        rebuilt.entries.len(),
                        backup_path.display()
                    );
                }
            }
        }
        adamantine_backup::index::save_index(&index_path, &rebuilt)?;

        println!("Rebuilt index with {} entry/entries.", rebuilt.entries.len());
        Ok(())
    })
}

fn needs_archived_keys(index: &BackupIndex, keys: Option<&KeySet>) -> bool {
    let kek = adamantine_backup::crypto::resolve_backup_key(keys);
    let current_fp = kek.map(adamantine_backup::crypto::compute_kek_fingerprint);
    index.entries.iter().any(|entry| {
        matches!(
            key_status(chain_root(index, entry), current_fp.as_deref()),
            KeyStatus::Archived(_) | KeyStatus::ArchivedUnknown
        )
    })
}

fn resolve_archived_keys(
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
) -> Result<Option<KeySet>> {
    let interactive = crate::interactive::is_interactive();
    let passkey = match passkey {
        Some(passkey) => passkey,
        None if askpass_program.is_some() || interactive => validation::read_passkey(
            validation::PasskeyKind::Archived,
            askpass_program,
            interactive,
        )?,
        None => return Ok(None),
    };
    if passkey.is_empty() {
        bail!("no passkey provided");
    }
    Ok(Some(validation::derive_keys(data_dir, passkey)?))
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
        let io_error = || io::Error::other("disk full");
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
