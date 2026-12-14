//! Legacy file-based storage detection and migration utility download.

use crate::update;
use crate::update::asset::{download_asset, release_asset, write_executable};
use crate::validation::{self, PasskeyKind};
use adamantine_app::data_dir::{data_flag, with_suffix};
use adamantine_app::data_dir_validation::legacy_dir_count;
use adamantine_app::update_check::{DEFAULT_API_BASE, REPO, build_client, fetch_release_by_tag};
use anyhow::{Context, Result};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use tokio::process::Command;
use tracing::Instrument as _;
use zeroize::Zeroizing;

pub async fn check_and_run_migration(
    no_encrypt: bool,
    passkey: &mut Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
    github_token: Option<&str>,
) -> Result<()> {
    let data_dir = adamantine_config::data_dir();
    let db_path = data_dir.join("data.db");
    let db_exists = db_path.exists();

    if db_exists {
        tracing::debug!(
            phase = "check",
            result = "skipped",
            reason = "db_present",
            db_exists = true,
            "legacy.migration"
        );
        return Ok(());
    }

    let legacy_dirs_found = legacy_dir_count(&data_dir);
    let has_legacy = legacy_dirs_found > 0;

    tracing::debug!(
        phase = "check",
        db_exists = db_exists,
        has_legacy = has_legacy,
        legacy_dirs_found = legacy_dirs_found,
        "legacy.migration"
    );

    if !has_legacy {
        tracing::debug!(
            phase = "skipped",
            result = "skipped",
            reason = "no_legacy_data",
            "legacy.migration"
        );
        return Ok(());
    }

    if !no_encrypt && passkey.is_none() && askpass_program.is_some() {
        *passkey = Some(validation::read_passkey(
            PasskeyKind::Current,
            askpass_program,
            crate::interactive::is_interactive(),
        )?);
    }
    let passkey = passkey.as_deref().map(String::as_str);

    if !no_encrypt && passkey.is_none() {
        tracing::warn!(
            phase = "check",
            result = "error",
            reason = "no_encryption_choice",
            "legacy.migration"
        );
        anyhow::bail!(
            "legacy data detected but no encryption choice was provided; \
             pass {} with --no-encrypt to migrate as plaintext, or with --passkey \
             (or set ADAMANTINE_PASSKEY or ADAMANTINE_ASKPASS) to migrate as encrypted",
            data_flag(&data_dir)
        );
    }

    eprintln!("Legacy file-based data detected. Migration to SQLite is required.");

    let migrate_name = format!("migrate{}", std::env::consts::EXE_SUFFIX);

    let exe_dir = std::env::current_exe()
        .context("read current executable path")?
        .parent()
        .ok_or_else(|| anyhow::anyhow!("current executable has no parent directory"))?
        .to_owned();

    let migrate_path = {
        let candidate = exe_dir.join(&migrate_name);
        candidate.exists().then_some(candidate)
    };

    tracing::debug!(
        phase = "locate_utility",
        found = migrate_path.is_some(),
        channel = update::CHANNEL,
        "legacy.migration"
    );

    let (migrate_path, was_downloaded) = if let Some(path) = migrate_path {
        (path, false)
    } else {
        eprintln!("Migration utility not found.");

        let channel = update::CHANNEL;
        if channel == "unknown" {
            anyhow::bail!(
                "Legacy data directory needs migration but no '{}' binary found.\n\
                 Download it from: https://github.com/{}/releases/tag/legacy-migrate",
                migrate_name,
                REPO,
            );
        }

        if !io::stdin().is_terminal() {
            anyhow::bail!(
                "Legacy data directory needs migration. Download the migration utility from\n\
                 https://github.com/{}/releases/tag/legacy-migrate or run in an interactive terminal.",
                REPO,
            );
        }

        let accepted = tokio::task::spawn_blocking(confirm_download).await??;
        tracing::debug!(
            phase = "prompt_download",
            result = if accepted { "accepted" } else { "declined" },
            "legacy.migration"
        );
        if !accepted {
            anyhow::bail!("Migration required. Cannot continue without migrating data.");
        }

        let dest = exe_dir.join(&migrate_name);

        download_migrate_binary(&dest, github_token).await?;
        (dest, true)
    };

    eprintln!("Running migration...");
    let mut cmd = Command::new(&migrate_path);
    cmd.arg("-d").arg(&data_dir);

    if no_encrypt {
        cmd.arg("--no-encrypt");
    }
    if let Some(passkey) = passkey {
        cmd.env("LIBLLM_PASSKEY", passkey);
    }

    let status = cmd
        .status()
        .instrument(tracing::info_span!(
            "legacy.migration.run",
            path = %migrate_path.display(),
            no_encrypt,
            has_passkey = passkey.is_some()
        ))
        .await
        .context("failed to run migration utility")?;

    if was_downloaded {
        let removed = std::fs::remove_file(&migrate_path).is_ok();
        tracing::debug!(
            phase = "cleanup",
            was_downloaded = true,
            removed = removed,
            "legacy.migration"
        );
    }

    let exit_code = status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "none".to_owned());
    tracing::info!(
        phase = "exit",
        exit_code = exit_code.as_str(),
        result = if status.success() { "ok" } else { "error" },
        "legacy.migration.run"
    );

    if !status.success() {
        anyhow::bail!(
            "Migration failed with exit code: {}",
            status.code().unwrap_or(-1)
        );
    }

    eprintln!("Migration complete.");
    Ok(())
}

fn confirm_download() -> Result<bool> {
    eprint!("Download migration utility from GitHub? [Y/n] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().is_empty() || answer.trim().eq_ignore_ascii_case("y"))
}

async fn download_migrate_binary(dest: &Path, github_token: Option<&str>) -> Result<()> {
    let client = build_client(github_token)?;
    let release = fetch_release_by_tag(&client, DEFAULT_API_BASE, "legacy-migrate").await?;
    let asset = release_asset(&release, "migrate").context(format!(
        "no migration utility found for this platform ({}) in the legacy-migrate release",
        update::TARGET,
    ))?;

    eprintln!("Downloading {}...", asset.name);
    let bytes = download_asset(&client, asset, "migration utility").await?;
    // A later run uses whatever is at `dest` without downloading, so only a whole file goes there.
    let unfinished = with_suffix(dest, ".tmp");
    write_executable(&unfinished, &bytes, "migration utility")?;
    std::fs::rename(&unfinished, dest).context("failed to put the migration utility in place")?;
    tracing::info!(phase = "download", result = "ok", path = %dest.display(), "legacy.migration");

    eprintln!("Saved to {}", dest.display());
    Ok(())
}
