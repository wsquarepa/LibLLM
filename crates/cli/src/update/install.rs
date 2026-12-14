//! Installing a release over the running binary, and the confirmations that come first.

use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};

use adamantine_app::data_dir::with_suffix;
use adamantine_app::update_check::{
    Asset, CommitComparison, DEFAULT_API_BASE, Release, compare_commit, fetch_release_by_tag,
    fetch_releases, parse_release_hash, parse_version_tag, stable_releases,
};
use adamantine_core::text::error_chain;

use super::asset::{download_asset, release_asset, write_executable};
use super::{CHANNEL, TARGET};
use crate::interactive::{DefaultAnswer, ask};

/// Whether the running binary is `release`. Commits are compared when the release records one.
/// A stable release made for an existing tag records a branch name instead, so a stable build
/// counts as that release when its version matches (`version_matches`).
fn is_running_build(
    running_commit: &str,
    channel: &str,
    release: &Release,
    version_matches: bool,
) -> bool {
    match compare_commit(running_commit, release) {
        CommitComparison::Same => true,
        CommitComparison::Different => false,
        CommitComparison::Unknown => channel == "stable" && version_matches,
    }
}

/// Downloads `asset` and puts it in place of the running binary.
async fn replace_running_binary(client: &reqwest::Client, asset: &Asset) -> Result<()> {
    let bytes = download_asset(client, asset, "binary").await?;
    let exe_path =
        std::env::current_exe().context("failed to determine current executable path")?;
    replace_binary(&exe_path, &bytes)
}

/// Puts `bytes` in place of the binary at `exe_path`. The new file is written next to it first,
/// so a failed write leaves the old binary untouched, and the old binary is moved back when the
/// final rename fails. When that fails too, the error names where the old binary is.
fn replace_binary(exe_path: &Path, bytes: &[u8]) -> Result<()> {
    let install_start = Instant::now();
    let tmp_path = with_suffix(exe_path, ".tmp");
    let old_path = with_suffix(exe_path, ".old");

    write_executable(&tmp_path, bytes, "temporary file")?;

    if old_path.exists() {
        remove_old_binary(&old_path);
    }
    std::fs::rename(exe_path, &old_path).context("failed to move current binary aside")?;
    if let Err(e) = std::fs::rename(&tmp_path, exe_path) {
        let moved_back = std::fs::rename(&old_path, exe_path);
        let install_elapsed = install_start.elapsed().as_secs_f64() * 1000.0;
        tracing::error!(phase = "rollback", result = "error", exe_path = %exe_path.display(), elapsed_ms = install_elapsed, err = %error_chain(&e), "update.install");
        let failed = Err(e).context("failed to install new binary");
        return match moved_back {
            Ok(()) => failed,
            Err(error) => failed.context(format!(
                "the old binary could not be moved back ({error}); it is at {}",
                old_path.display()
            )),
        };
    }
    remove_old_binary(&old_path);

    let install_elapsed = install_start.elapsed().as_secs_f64() * 1000.0;
    tracing::info!(phase = "install", result = "ok", exe_path = %exe_path.display(), elapsed_ms = install_elapsed, "update.install");

    Ok(())
}

/// Removes the binary an update replaced. One that stays does no harm: the next update removes or
/// replaces it.
fn remove_old_binary(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        tracing::warn!(phase = "cleanup", result = "error", path = %path.display(), error = %error, "update.install");
    }
}

/// Installs `release`, or only prints `already_running` when that is `Some`. `installed` begins
/// the closing line, which `install` ends with the release's commit.
async fn install(
    client: &reqwest::Client,
    release: &Release,
    already_running: Option<String>,
    installed: String,
) -> Result<()> {
    let asset = release_asset(release, "admc").context(format!(
        "no asset found for this platform ({TARGET}) in the release"
    ))?;

    if let Some(message) = already_running {
        tracing::info!(
            tag = release.tag_name.as_str(),
            result = "skipped",
            reason = "up_to_date",
            "update.check"
        );
        println!("{message}");
        return Ok(());
    }

    println!("Downloading {}...", asset.name);
    replace_running_binary(client, asset).await?;

    let hash_display = release
        .body
        .as_deref()
        .and_then(parse_release_hash)
        .unwrap_or("unknown");
    println!("{installed} (commit {hash_display}).");
    Ok(())
}

pub(super) async fn update_stable(client: &reqwest::Client) -> Result<()> {
    let releases = fetch_releases(client, DEFAULT_API_BASE).await?;
    let (version, release) = stable_releases(&releases)
        .into_iter()
        .next()
        .context("no stable releases published")?;

    let running = is_running_build(
        adamantine_app::build_info::COMMIT,
        CHANNEL,
        release,
        version.to_string() == env!("CARGO_PKG_VERSION"),
    );
    let already_running = running.then(|| {
        format!(
            "Already up to date ({} commit {}).",
            release.tag_name,
            adamantine_app::build_info::COMMIT
        )
    });
    install(
        client,
        release,
        already_running,
        format!("Updated to {}", release.tag_name),
    )
    .await
}

pub(super) async fn update_to_tag(client: &reqwest::Client, tag: &str) -> Result<()> {
    let release = fetch_release_by_tag(client, DEFAULT_API_BASE, tag).await?;

    let is_version = parse_version_tag(tag).is_some();
    let installed_tag = if is_version {
        Some(format!("v{}", env!("CARGO_PKG_VERSION")))
    } else if CHANNEL == tag {
        Some(CHANNEL.to_string())
    } else {
        None
    };

    let running = installed_tag.as_deref() == Some(tag)
        && is_running_build(
            adamantine_app::build_info::COMMIT,
            CHANNEL,
            &release,
            is_version,
        );
    let already_running = running.then(|| {
        format!(
            "Already up to date on '{tag}' (commit {}).",
            adamantine_app::build_info::COMMIT
        )
    });
    let installed = if is_version {
        format!("Switched to {tag}")
    } else {
        format!("Switched to branch '{tag}'")
    };
    install(client, &release, already_running, installed).await
}

/// A step of an update that can cost the user their data, and what to say about it.
pub(super) struct Risk<'a> {
    kind: &'static str,
    from: &'a str,
    to: &'a str,
    warning: String,
    refusal: String,
}

impl<'a> Risk<'a> {
    pub(super) fn channel_switch(to: &'a str) -> Self {
        Self {
            kind: "channel_switch",
            from: CHANNEL,
            to,
            warning: format!(
                "WARNING: You are currently on '{CHANNEL}'.\n\
                 Switching to '{to}' may cause issues if your current build introduced\n\
                 data format changes that '{to}' does not yet support.\n\
                 Your data directory could become unreadable."
            ),
            refusal: format!(
                "Currently on '{CHANNEL}'. \
                 Switching channels in a non-interactive terminal requires --yes."
            ),
        }
    }

    pub(super) fn downgrade(to: &'a str) -> Self {
        let from = concat!("v", env!("CARGO_PKG_VERSION"));
        Self {
            kind: "downgrade",
            from,
            to,
            warning: format!(
                "WARNING: Downgrading from {from} to {to}.\n\
                 Older builds may not understand data written by newer ones; \
                 your data directory could become unreadable."
            ),
            refusal: format!("Downgrading to '{to}' in a non-interactive terminal requires --yes."),
        }
    }

    /// The reason logged when the user declines.
    pub(super) fn declined_reason(&self) -> String {
        format!("{}_declined", self.kind)
    }
}

/// Whether the user accepts `risk`: always with `yes`, never without a terminal (an error that
/// asks for `--yes`), otherwise after the warning on stderr and a `Continue? [y/N]` question.
pub(super) fn confirm(risk: &Risk<'_>, yes: bool) -> Result<bool> {
    let Risk {
        kind,
        from,
        to,
        warning,
        refusal,
    } = risk;
    if yes {
        tracing::info!(
            kind,
            from,
            to,
            result = "confirmed",
            reason = "yes_flag",
            "update.confirm"
        );
        return Ok(true);
    }
    if !io::stdin().is_terminal() {
        tracing::warn!(
            kind,
            from,
            to,
            result = "error",
            reason = "non_interactive",
            "update.confirm"
        );
        anyhow::bail!("{refusal}");
    }
    eprintln!("{warning}");
    let confirmed = ask("\nContinue?", DefaultAnswer::No)?;
    tracing::info!(
        kind,
        from,
        to,
        result = if confirmed { "confirmed" } else { "declined" },
        "update.confirm"
    );
    Ok(confirmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_binary_leaves_no_other_file_beside_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let exe = dir.path().join("admc");
        std::fs::write(&exe, b"old").expect("the running binary");
        std::fs::write(with_suffix(&exe, ".old"), b"older").expect("a leftover");

        replace_binary(&exe, b"new").expect("replaced");

        assert_eq!(std::fs::read(&exe).expect("read"), b"new");
        assert_eq!(std::fs::read_dir(dir.path()).expect("listed").count(), 1);
    }

    #[test]
    fn a_failed_write_leaves_the_old_binary() {
        let dir = tempfile::tempdir().expect("temp dir");
        let exe = dir.path().join("admc");
        std::fs::write(&exe, b"old").expect("the running binary");
        std::fs::create_dir(with_suffix(&exe, ".tmp")).expect("something in the way");

        replace_binary(&exe, b"new").expect_err("the new file cannot be written");

        assert_eq!(std::fs::read(&exe).expect("read"), b"old");
    }

    fn release_targeting(target_commitish: &str) -> Release {
        serde_json::from_value(serde_json::json!({
            "tag_name": "v4.0.0",
            "html_url": "https://example.com/release",
            "target_commitish": target_commitish,
            "body": null,
            "assets": [],
        }))
        .expect("release parses")
    }

    fn full_sha(prefix: &str) -> String {
        format!("{prefix}{}", "0".repeat(40 - prefix.len()))
    }

    #[test]
    fn a_release_created_from_the_running_commit_is_the_running_build() {
        let release = release_targeting(&full_sha("1234567"));
        assert!(is_running_build("1234567", "preview", &release, false));
        assert!(is_running_build("12345670", "preview", &release, false));
    }

    #[test]
    fn a_release_created_from_another_commit_is_not_the_running_build_even_at_the_same_version() {
        let release = release_targeting(&full_sha("1234567"));
        assert!(!is_running_build("7654321", "stable", &release, true));
    }

    #[test]
    fn a_stable_release_made_for_a_tag_is_matched_by_version() {
        let release = release_targeting("master");
        assert!(is_running_build("7654321", "stable", &release, true));
        assert!(!is_running_build("7654321", "stable", &release, false));
        assert!(!is_running_build("7654321", "preview", &release, true));
    }
}
