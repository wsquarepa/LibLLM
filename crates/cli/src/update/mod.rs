//! Self-update mechanism via GitHub release downloads.
//!
//! Entry point is [`run`]. [`build_client`] and [`fetch_release`] (from the application
//! crate's release lookup) are also used by the legacy-migration path.

mod github;
mod install;
mod version;

pub use adamantine_app::update_check::{Asset, REPO, Release, build_client, fetch_release};
pub use github::{BranchEntry, build_branch_list};

use adamantine_app::update_check::UpdateCheckError;
use anyhow::Result;

use install::{confirm_channel_switch, confirm_downgrade, update_stable, update_to_tag};
use version::{is_stable_target, normalize_tag, should_warn_downgrade};

pub const CHANNEL: &str = adamantine_app::build_info::CHANNEL;

pub const TARGET: &str = const {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "aarch64-pc-windows-msvc"
    }
};

/// GitHub answers 404 rather than 403 for a private repository the request may not see.
const ACCESS_DENIED_STATUSES: [u16; 2] = [401, 404];

/// Updates this binary to the release `branch` names, or the newest stable release. A lookup
/// GitHub refuses gains a hint about `GITHUB_TOKEN`/`GH_TOKEN`, worded by whether a token was
/// sent.
pub async fn run(branch: Option<String>, yes: bool, github_token: Option<&str>) -> Result<()> {
    perform_update(branch, yes, github_token)
        .await
        .map_err(|error| with_access_hint(error, github_token.is_some()))
}

fn with_access_hint(error: anyhow::Error, token_sent: bool) -> anyhow::Error {
    let refused = error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<UpdateCheckError>(),
            Some(UpdateCheckError::HttpStatus { status, .. })
                if ACCESS_DENIED_STATUSES.contains(&status.as_u16())
        )
    });
    if !refused {
        return error;
    }
    error.context(if token_sent {
        "GitHub refused the release lookup; check that your token has repository access"
    } else {
        "GitHub refused the release lookup; if the repository is private, set GITHUB_TOKEN or GH_TOKEN"
    })
}

async fn perform_update(
    branch: Option<String>,
    yes: bool,
    github_token: Option<&str>,
) -> Result<()> {
    if CHANNEL == "unknown" {
        tracing::warn!(
            phase = "start",
            result = "error",
            reason = "not_installed",
            "update.run"
        );
        anyhow::bail!("This build was not installed from a release. Use install.sh to install.");
    }

    tracing::info!(
        phase = "start",
        channel = CHANNEL,
        target = branch.as_deref().unwrap_or("stable"),
        interactive = crate::interactive::is_interactive(),
        "update.run"
    );

    let client = build_client(github_token)?;

    let resolved = match branch {
        Some(name) => Some(name),
        None if crate::interactive::is_interactive() => match github::pick_branch(&client).await? {
            Some(name) => Some(name),
            None => return Ok(()),
        },
        None => None,
    };

    let target_raw = resolved.as_deref().unwrap_or("stable");
    let target = normalize_tag(target_raw);

    let target_is_stable = is_stable_target(&target);
    let source_is_stable = CHANNEL == "stable";
    let switching_channels = source_is_stable != target_is_stable
        || (!source_is_stable && !target_is_stable && CHANNEL != target);

    if switching_channels && !confirm_channel_switch(&target, yes)? {
        tracing::info!(
            phase = "cancel",
            reason = "channel_switch_declined",
            "update.run"
        );
        println!("Cancelled.");
        return Ok(());
    }

    if should_warn_downgrade(CHANNEL, &target, env!("CARGO_PKG_VERSION"))
        && !confirm_downgrade(&target, yes)?
    {
        tracing::info!(
            phase = "cancel",
            reason = "downgrade_declined",
            "update.run"
        );
        println!("Cancelled.");
        return Ok(());
    }

    if target == "stable" {
        update_stable(&client).await
    } else {
        update_to_tag(&client, &target).await
    }
}

#[cfg(test)]
mod tests {
    use reqwest::StatusCode;

    use super::*;

    fn refused(status: StatusCode) -> anyhow::Error {
        anyhow::Error::new(UpdateCheckError::HttpStatus {
            url: "https://api.github.com/repos/x/y/releases".to_owned(),
            status,
            body_excerpt: String::new(),
            source: None,
        })
    }

    #[test]
    fn a_refused_lookup_without_a_token_suggests_setting_one() {
        let message = format!(
            "{:#}",
            with_access_hint(refused(StatusCode::NOT_FOUND), false)
        );
        assert!(
            message.contains("set GITHUB_TOKEN or GH_TOKEN"),
            "{message}"
        );
        assert!(message.contains("returned 404"), "{message}");
    }

    #[test]
    fn a_refused_lookup_with_a_token_suggests_checking_its_access() {
        let message = format!(
            "{:#}",
            with_access_hint(refused(StatusCode::UNAUTHORIZED), true)
        );
        assert!(message.contains("token has repository access"), "{message}");
    }

    #[test]
    fn other_failures_get_no_token_hint() {
        let message = format!(
            "{:#}",
            with_access_hint(refused(StatusCode::INTERNAL_SERVER_ERROR), false)
        );
        assert!(!message.contains("GITHUB_TOKEN"), "{message}");
    }
}
