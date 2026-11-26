//! The interactive release picker: which tags and channels the `update` command offers.

use adamantine_app::update_check::{DEFAULT_API_BASE, Release, fetch_releases, parse_version_tag};
use anyhow::Result;

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct BranchEntry {
    pub tag: String,
    pub display: String,
    pub current: bool,
}

pub fn build_branch_list(
    releases: &[Release],
    channel: &str,
    current_version: &str,
) -> Vec<BranchEntry> {
    let mut stable: Vec<(semver::Version, &Release)> = releases
        .iter()
        .filter(|r| !r.prerelease)
        .filter_map(|r| parse_version_tag(&r.tag_name).map(|v| (v, r)))
        .collect();
    stable.sort_by(|a, b| b.0.cmp_precedence(&a.0));

    let running: Option<semver::Version> = if channel == "stable" {
        semver::Version::parse(current_version).ok()
    } else {
        None
    };

    let mut out: Vec<BranchEntry> = Vec::new();
    let mut stable_iter = stable.iter();

    if let Some((version, release)) = stable_iter.next() {
        let is_current = running.as_ref().is_some_and(|r| r == version);
        out.push(BranchEntry {
            tag: release.tag_name.clone(),
            display: release.tag_name.clone(),
            current: is_current,
        });
    }

    if let Some(preview) = releases
        .iter()
        .find(|r| r.prerelease && r.tag_name == "preview")
    {
        out.push(BranchEntry {
            tag: preview.tag_name.clone(),
            display: preview.tag_name.clone(),
            current: channel == "preview",
        });
    }

    for release in releases.iter() {
        if !release.prerelease {
            continue;
        }
        if release.tag_name == "stable"
            || release.tag_name == "preview"
            || parse_version_tag(&release.tag_name).is_some()
        {
            continue;
        }
        out.push(BranchEntry {
            tag: release.tag_name.clone(),
            display: release.tag_name.clone(),
            current: release.tag_name == channel,
        });
    }

    for (version, release) in stable_iter {
        let is_current = running.as_ref().is_some_and(|r| r == version);
        out.push(BranchEntry {
            tag: release.tag_name.clone(),
            display: release.tag_name.clone(),
            current: is_current,
        });
    }

    out
}

pub(super) async fn pick_branch(client: &reqwest::Client) -> Result<Option<String>> {
    tracing::debug!(phase = "start", "update.interactive");
    let releases = fetch_releases(client, DEFAULT_API_BASE).await?;
    let entries = build_branch_list(&releases, super::CHANNEL, env!("CARGO_PKG_VERSION"));

    if entries.is_empty() {
        anyhow::bail!("No releases available to install.");
    }

    let rows: Vec<String> = entries
        .iter()
        .map(|entry| {
            if entry.current {
                format!("{} (current)", entry.display)
            } else {
                entry.display.clone()
            }
        })
        .collect();

    let default = entries.iter().position(|e| e.current).unwrap_or(0);
    let Some(index) =
        crate::interactive::arrow_select("Select a release channel:", &rows, default)?
    else {
        tracing::debug!(phase = "cancelled", "update.interactive");
        return Ok(None);
    };

    let selected = entries[index].tag.clone();
    tracing::debug!(
        phase = "branch_selected",
        branch = selected.as_str(),
        "update.interactive"
    );
    Ok(Some(selected))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, prerelease: bool) -> Release {
        Release {
            tag_name: tag.to_string(),
            html_url: String::new(),
            target_commitish: String::new(),
            body: None,
            assets: Vec::new(),
            prerelease,
        }
    }

    #[test]
    fn build_list_puts_highest_semver_first_with_bare_tag() {
        let releases = vec![
            rel("v2.4.0", false),
            rel("v2.6.0", false),
            rel("v2.5.0", false),
            rel("feat/foo", true),
        ];
        let list = build_branch_list(&releases, "stable", "2.6.0");
        assert_eq!(list[0].tag, "v2.6.0");
        assert_eq!(list[0].display, "v2.6.0");
        assert!(list[0].current);
    }

    #[test]
    fn build_list_orders_highest_then_preview_then_branches_then_older_stables() {
        let releases = vec![
            rel("v2.4.0", false),
            rel("v2.6.0", false),
            rel("v2.5.0", false),
            rel("feat/foo", true),
            rel("preview", true),
            rel("feat/bar", true),
        ];
        let list = build_branch_list(&releases, "stable", "2.6.0");
        let names: Vec<&str> = list.iter().map(|e| e.tag.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "v2.6.0", "preview", "feat/foo", "feat/bar", "v2.5.0", "v2.4.0"
            ]
        );
    }

    #[test]
    fn build_list_marks_preview_current_on_preview_channel() {
        let releases = vec![rel("v2.6.0", false), rel("preview", true)];
        let list = build_branch_list(&releases, "preview", "2.6.0");
        let preview = list.iter().find(|e| e.tag == "preview").unwrap();
        assert!(preview.current);
    }

    #[test]
    fn build_list_omits_preview_section_when_not_published() {
        let releases = vec![rel("v2.6.0", false), rel("feat/foo", true)];
        let list = build_branch_list(&releases, "stable", "2.6.0");
        assert!(!list.iter().any(|e| e.tag == "preview"));
    }

    #[test]
    fn build_list_keeps_all_stable_versions_sorted_desc() {
        let releases = vec![
            rel("v2.4.0", false),
            rel("v2.6.0", false),
            rel("v2.1.0", false),
            rel("v2.5.0", false),
            rel("v2.2.0", false),
            rel("v2.3.0", false),
        ];
        let list = build_branch_list(&releases, "stable", "2.6.0");
        let stable_rows: Vec<&str> = list
            .iter()
            .filter(|e| e.tag.starts_with('v'))
            .map(|e| e.tag.as_str())
            .collect();
        assert_eq!(
            stable_rows,
            vec!["v2.6.0", "v2.5.0", "v2.4.0", "v2.3.0", "v2.2.0", "v2.1.0"]
        );
    }

    #[test]
    fn build_list_marks_running_version_current_even_when_far_below_latest() {
        let releases = vec![
            rel("v2.10.0", false),
            rel("v2.9.0", false),
            rel("v2.8.0", false),
            rel("v2.7.0", false),
            rel("v2.6.0", false),
            rel("v2.5.0", false),
        ];
        let list = build_branch_list(&releases, "stable", "2.5.0");
        let v250 = list.iter().find(|e| e.tag == "v2.5.0").unwrap();
        assert!(v250.current);
        assert_eq!(list.iter().filter(|e| e.current).count(), 1);
    }

    #[test]
    fn build_list_excludes_v_tags_from_prerelease_section() {
        let releases = vec![
            rel("v2.6.0", false),
            rel("v2.0.0-beta", true),
            rel("feat/foo", true),
        ];
        let list = build_branch_list(&releases, "stable", "2.6.0");
        assert!(!list.iter().any(|e| e.tag == "v2.0.0-beta"));
        assert!(list.iter().any(|e| e.tag == "feat/foo"));
    }

    #[test]
    fn build_list_marks_branch_channel_current_on_matching_prerelease() {
        let releases = vec![
            rel("v2.6.0", false),
            rel("feat/foo", true),
            rel("feat/bar", true),
        ];
        let list = build_branch_list(&releases, "feat/foo", "2.6.0");
        let foo = list.iter().find(|e| e.tag == "feat/foo").unwrap();
        let bar = list.iter().find(|e| e.tag == "feat/bar").unwrap();
        assert!(foo.current);
        assert!(!bar.current);
    }

    #[test]
    fn build_list_excludes_literal_stable_tag_from_prereleases() {
        let releases = vec![
            rel("v2.6.0", false),
            rel("stable", true),
            rel("feat/foo", true),
        ];
        let list = build_branch_list(&releases, "stable", "2.6.0");
        assert!(!list.iter().any(|e| e.tag == "stable"));
        assert!(list.iter().any(|e| e.tag == "feat/foo"));
    }

    #[test]
    fn build_list_returns_empty_when_no_releases() {
        let list = build_branch_list(&[], "stable", "2.6.0");
        assert!(list.is_empty());
    }
}
