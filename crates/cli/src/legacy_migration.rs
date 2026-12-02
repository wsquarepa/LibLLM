//! Legacy file-based storage detection and migration utility download.

use crate::update;
use crate::validation::{self, PasskeyKind};
use adamantine_app::data_dir_validation::legacy_dir_count;
use adamantine_app::update_check::{REPO, build_client, fetch_release};
use anyhow::{Context, Result};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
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
             pass --no-encrypt to migrate as plaintext, or --passkey \
             (or set ADAMANTINE_PASSKEY or ADAMANTINE_ASKPASS) to migrate as encrypted"
        );
    }

    eprintln!("Legacy file-based data detected. Migration to SQLite is required.");

    let migrate_name = if cfg!(target_os = "windows") {
        "migrate.exe"
    } else {
        "migrate"
    };

    let exe_dir = std::env::current_exe()
        .context("read current executable path")?
        .parent()
        .ok_or_else(|| anyhow::anyhow!("current executable has no parent directory"))?
        .to_owned();

    let migrate_path = {
        let candidate = exe_dir.join(migrate_name);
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

        let stdin = io::stdin();
        if !stdin.is_terminal() {
            anyhow::bail!(
                "Legacy data directory needs migration. Download the migration utility from\n\
                 https://github.com/{}/releases/tag/legacy-migrate or run in an interactive terminal.",
                REPO,
            );
        }

        eprint!("Download migration utility from GitHub? [Y/n] ");
        io::stderr().flush()?;
        let mut answer = String::new();
        stdin.read_line(&mut answer)?;
        let accepted = answer.trim().is_empty() || answer.trim().eq_ignore_ascii_case("y");
        tracing::debug!(
            phase = "prompt_download",
            result = if accepted { "accepted" } else { "declined" },
            "legacy.migration"
        );
        if !accepted {
            anyhow::bail!("Migration required. Cannot continue without migrating data.");
        }

        let dest = exe_dir.join(migrate_name);

        download_migrate_binary(&dest, github_token).await?;
        (dest, true)
    };

    eprintln!("Running migration...");
    let mut cmd = std::process::Command::new(&migrate_path);
    cmd.arg("-d").arg(&data_dir);

    if no_encrypt {
        cmd.arg("--no-encrypt");
    }
    if let Some(passkey) = passkey {
        cmd.env("LIBLLM_PASSKEY", passkey);
    }

    let migrate_path_str = migrate_path.display().to_string();
    let status = adamantine_core::timed_result!(describe = crate::anyhow_chain;
        tracing::Level::INFO,
        "legacy.migration.run",
        path = migrate_path_str.as_str(),
        no_encrypt = no_encrypt,
        has_passkey = passkey.is_some() ;
        { cmd.status().context("failed to run migration utility") }
    )?;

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

async fn download_migrate_binary(dest: &std::path::Path, github_token: Option<&str>) -> Result<()> {
    let start = std::time::Instant::now();
    let client = build_client(github_token)?;

    let url = format!(
        "https://api.github.com/repos/{}/releases/tags/legacy-migrate",
        REPO,
    );
    let release = fetch_release(&client, &url).await?;

    let expected_name = if cfg!(target_os = "windows") {
        format!("migrate-{}.exe", update::TARGET)
    } else {
        format!("migrate-{}", update::TARGET)
    };

    let asset = release
        .assets
        .iter()
        .find(|a| a.name == expected_name)
        .context(format!(
            "no migration utility found for this platform ({}) in the legacy-migrate release",
            update::TARGET,
        ))?;

    eprintln!("Downloading {}...", asset.name);

    let resp = client
        .get(&asset.url)
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .send()
        .await
        .context("failed to download migration utility")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::warn!(
            asset = asset.name.as_str(),
            result = "error",
            status = status.as_u16(),
            elapsed_ms = elapsed_ms,
            "legacy.migration.download"
        );
        anyhow::bail!("download failed with status {status}");
    }

    let bytes = resp.bytes().await.context("failed to read download")?;
    std::fs::write(dest, &bytes).context("failed to write migration utility")?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755))
            .context("failed to set executable permissions")?;
    }

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    tracing::info!(asset = asset.name.as_str(), result = "ok", bytes = bytes.len(), dest = %dest.display(), elapsed_ms = elapsed_ms, "legacy.migration.download");

    eprintln!("Saved to {}", dest.display());
    Ok(())
}
