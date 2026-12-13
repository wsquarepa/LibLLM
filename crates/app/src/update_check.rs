//! Release lookup against the GitHub Releases API: the HTTP client, the release types, and the
//! check that decides whether a newer release exists for the running build. Nothing here
//! downloads or installs a binary; the CLI's installer builds on these types.

use std::time::Instant;

use adamantine_core::text::error_chain;
use adamantine_protocol::redact::shown_url;
use reqwest::StatusCode;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::data_dir::DEV_CHANNEL;
use crate::settings::Environment;

pub const REPO: &str = "wsquarepa/Adamantine";
pub const DEFAULT_API_BASE: &str = "https://api.github.com";

const USER_AGENT: &str = "admc-updater";
const RELEASES_PER_PAGE: u32 = 100;
const ERROR_BODY_EXCERPT_BYTES: usize = 512;
const STABLE_CHANNEL: &str = "stable";
const MIN_COMMIT_HASH_LEN: usize = 7;
const FULL_SHA_MIN_LEN: usize = 40;

#[derive(Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    /// What the release was created from. CI creates preview and branch releases with the full
    /// commit SHA; a release made for an existing tag names a branch instead.
    pub target_commitish: String,
    pub body: Option<String>,
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub prerelease: bool,
}

#[derive(Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// Parses `v1.2.3` into a version. Branch names, `stable` and bare `1.2.3` are not version tags.
pub fn parse_version_tag(tag: &str) -> Option<semver::Version> {
    tag.strip_prefix('v')
        .and_then(|rest| semver::Version::parse(rest).ok())
}

/// The stable releases (not pre-releases, tagged `vMAJOR.MINOR.PATCH`), newest first.
pub fn stable_releases(releases: &[Release]) -> Vec<(semver::Version, &Release)> {
    let mut stable: Vec<_> = releases
        .iter()
        .filter(|release| !release.prerelease)
        .filter_map(|release| parse_version_tag(&release.tag_name).map(|v| (v, release)))
        .collect();
    stable.sort_by(|a, b| b.0.cmp_precedence(&a.0));
    stable
}

/// The commit a release was built from: the first bulleted `[hash](url)` link of its body.
pub fn parse_release_hash(body: &str) -> Option<&str> {
    let start = body.find("- [")?;
    let after = &body[start + "- [".len()..];
    let end = after.find("](")?;
    let hash = &after[..end];
    (hash.len() >= MIN_COMMIT_HASH_LEN && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .then_some(hash)
}

/// How a build's commit relates to the commit a release was created from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitComparison {
    Same,
    Different,
    /// The build has no usable commit, or the release was not created from a commit SHA.
    Unknown,
}

fn is_hex(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_hexdigit())
}

/// Compares the running build's (abbreviated) commit with the release's `target_commitish`.
/// The notes' hashes are not used: they omit `chore(release):` commits, so a build made at a
/// version bump finds its parent there, and their abbreviation length can differ from the
/// build's.
pub fn compare_commit(running_commit: &str, release: &Release) -> CommitComparison {
    let target = release.target_commitish.to_ascii_lowercase();
    let running = running_commit.to_ascii_lowercase();
    let target_is_sha = target.len() >= FULL_SHA_MIN_LEN && is_hex(&target);
    let running_is_commit = running.len() >= MIN_COMMIT_HASH_LEN && is_hex(&running);
    match (target_is_sha, running_is_commit) {
        (true, true) if target.starts_with(&running) => CommitComparison::Same,
        (true, true) => CommitComparison::Different,
        _ => CommitComparison::Unknown,
    }
}

pub fn build_client(token: Option<&str>) -> Result<reqwest::Client> {
    adamantine_protocol::crypto_provider::install_default_crypto_provider();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        reqwest::header::USER_AGENT,
        reqwest::header::HeaderValue::from_static(USER_AGENT),
    );

    if let Some(token) = token {
        let value = format!("Bearer {token}");
        let mut value: reqwest::header::HeaderValue = value
            .parse()
            .map_err(|source| UpdateCheckError::InvalidToken { source })?;
        value.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, value);
    }

    reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .map_err(|source| UpdateCheckError::BuildClient { source })
}

/// Fetches one release from a GitHub API URL.
async fn fetch_release(client: &reqwest::Client, url: &str) -> Result<Release> {
    let start = Instant::now();
    let release = fetch_json::<Release>(client, url).await;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    match &release {
        Ok(release) => tracing::info!(
            url,
            result = "ok",
            tag = release.tag_name.as_str(),
            asset_count = release.assets.len(),
            elapsed_ms,
            "update.fetch_release"
        ),
        Err(error) => tracing::warn!(
            url,
            result = "error",
            elapsed_ms,
            error = %error_chain(&error),
            "update.fetch_release"
        ),
    }
    release
}

/// Fetches the release published for `tag` from the API at `api_base`. Errors when the request
/// fails, no release has the tag, or the answer is not a release.
pub async fn fetch_release_by_tag(
    client: &reqwest::Client,
    api_base: &str,
    tag: &str,
) -> Result<Release> {
    fetch_release(
        client,
        &format!("{api_base}/repos/{REPO}/releases/tags/{tag}"),
    )
    .await
}

/// Lists the repository's releases from the API at `api_base` (production: [`DEFAULT_API_BASE`]).
pub async fn fetch_releases(client: &reqwest::Client, api_base: &str) -> Result<Vec<Release>> {
    let url = format!("{api_base}/repos/{REPO}/releases?per_page={RELEASES_PER_PAGE}");
    let releases = fetch_json::<Vec<Release>>(client, &url).await;
    if let Ok(releases) = &releases {
        tracing::info!(
            release_count = releases.len(),
            result = "ok",
            "update.fetch_releases"
        );
    }
    releases
}

async fn fetch_json<T: DeserializeOwned>(client: &reqwest::Client, url: &str) -> Result<T> {
    let mut response =
        client
            .get(url)
            .send()
            .await
            .map_err(|source| UpdateCheckError::Request {
                url: shown_url(url),
                source: source.without_url(),
            })?;
    let status = response.status();
    if !status.is_success() {
        let mut excerpt = Vec::new();
        let source = loop {
            let remaining = ERROR_BODY_EXCERPT_BYTES - excerpt.len();
            if remaining == 0 {
                break None;
            }
            match response.chunk().await {
                Ok(Some(chunk)) => excerpt.extend_from_slice(&chunk[..chunk.len().min(remaining)]),
                Ok(None) => break None,
                Err(source) => break Some(source.without_url()),
            }
        };
        return Err(UpdateCheckError::HttpStatus {
            url: shown_url(url),
            status,
            body_excerpt: String::from_utf8_lossy(&excerpt).into_owned(),
            source,
        });
    }
    response
        .json()
        .await
        .map_err(|source| UpdateCheckError::Decode {
            url: shown_url(url),
            status,
            source: source.without_url(),
        })
}

/// The running build as the release lookup sees it, and where to look.
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub api_base: String,
    pub github_token: Option<String>,
    /// `stable`, `preview`, a branch name, or [`DEV_CHANNEL`] for a developer build.
    pub channel: String,
    /// Semantic version of the running build; compared against stable releases.
    pub version: String,
    /// Commit of the running build (as abbreviated by git); compared against the commit a preview
    /// or branch release was created from.
    pub commit: String,
}

impl UpdateCheck {
    /// The check for this binary, against the production API with the GitHub token of
    /// `environment`, or against the API base it names instead. That base is not sent the
    /// token, which is GitHub's.
    pub fn for_this_build(environment: &Environment) -> Self {
        let (api_base, github_token) = match environment.update_api_base() {
            Some(api_base) => (api_base, None),
            None => (DEFAULT_API_BASE, environment.github_token()),
        };
        Self {
            api_base: api_base.to_owned(),
            github_token: github_token.map(str::to_owned),
            channel: crate::build_info::CHANNEL.to_owned(),
            version: crate::build_info::VERSION.to_owned(),
            commit: crate::build_info::COMMIT.to_owned(),
        }
    }
}

/// A release newer than the running build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewerRelease {
    /// What to tell the user: the semantic version for the stable channel, otherwise the
    /// channel tag and short commit of the release.
    pub version: String,
    pub html_url: String,
}

#[derive(Debug, Error)]
pub enum UpdateCheckError {
    #[error("invalid GitHub authorization token")]
    InvalidToken {
        #[source]
        source: reqwest::header::InvalidHeaderValue,
    },
    #[error("failed to build GitHub HTTP client")]
    BuildClient {
        #[source]
        source: reqwest::Error,
    },
    #[error("failed to request GitHub releases at {url}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("GitHub releases request to {url} returned {status}")]
    HttpStatus {
        url: String,
        status: StatusCode,
        /// Response text is kept out of the error message because servers can echo credentials.
        body_excerpt: String,
        #[source]
        source: Option<reqwest::Error>,
    },
    #[error("failed to decode GitHub releases at {url} (HTTP {status})")]
    Decode {
        url: String,
        status: StatusCode,
        #[source]
        source: reqwest::Error,
    },
    #[error("the running build's version {version:?} is not a semantic version")]
    InvalidRunningVersion {
        version: String,
        #[source]
        source: semver::Error,
    },
}

pub type Result<T> = std::result::Result<T, UpdateCheckError>;

/// Finds the release newer than the running build on its channel, if any. The stable channel
/// follows the highest stable version tag; a preview or branch channel follows the release
/// tagged with the channel name and counts as newer when it was created from another commit;
/// when the commits cannot be compared (see [`CommitComparison::Unknown`]) nothing is reported.
/// Developer builds have no channel, so no request is made and nothing is newer. Never
/// downloads or installs.
///
/// Returns a request, status or decode error when the API lookup fails,
/// and [`UpdateCheckError::InvalidRunningVersion`] when a stable build's version does not parse.
pub async fn check_for_update(check: &UpdateCheck) -> Result<Option<NewerRelease>> {
    if check.channel == DEV_CHANNEL {
        return Ok(None);
    }
    let outcome = lookup_update(check).await;
    if let Err(error) = &outcome {
        tracing::warn!(
            api_base = shown_url(&check.api_base),
            channel = %check.channel,
            error = %error_chain(&error),
            "update.check_failed"
        );
    }
    outcome
}

async fn lookup_update(check: &UpdateCheck) -> Result<Option<NewerRelease>> {
    let client = build_client(check.github_token.as_deref())?;
    let releases = fetch_releases(&client, &check.api_base).await?;
    if check.channel == STABLE_CHANNEL {
        newer_stable(&releases, &check.version)
    } else {
        Ok(newer_on_channel(&releases, &check.channel, &check.commit))
    }
}

fn newer_stable(releases: &[Release], running_version: &str) -> Result<Option<NewerRelease>> {
    let running = semver::Version::parse(running_version).map_err(|source| {
        UpdateCheckError::InvalidRunningVersion {
            version: running_version.to_owned(),
            source,
        }
    })?;
    let latest = stable_releases(releases).into_iter().next();
    Ok(latest
        .filter(|(version, _)| version.cmp_precedence(&running).is_gt())
        .map(|(version, release)| NewerRelease {
            version: version.to_string(),
            html_url: release.html_url.clone(),
        }))
}

fn newer_on_channel(
    releases: &[Release],
    channel: &str,
    running_commit: &str,
) -> Option<NewerRelease> {
    let release = releases
        .iter()
        .find(|release| release.prerelease && release.tag_name == channel)?;
    if compare_commit(running_commit, release) != CommitComparison::Different {
        return None;
    }
    let short = &release.target_commitish[..MIN_COMMIT_HASH_LEN];
    Some(NewerRelease {
        version: format!("{} ({short})", release.tag_name),
        html_url: release.html_url.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const MASTER: &str = "master";

    #[test]
    fn an_overridden_api_base_replaces_the_production_one_and_is_not_sent_the_github_token() {
        let check = |pairs: &[(&str, &str)]| {
            UpdateCheck::for_this_build(&Environment::from_lookup(|name| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }))
        };
        let token = ("GITHUB_TOKEN", "secret");

        for pairs in [vec![token], vec![token, ("ADAMANTINE_UPDATE_API_BASE", "")]] {
            let production = check(&pairs);
            assert_eq!(production.api_base, DEFAULT_API_BASE);
            assert_eq!(production.github_token.as_deref(), Some("secret"));
        }
        let overridden = check(&[token, ("ADAMANTINE_UPDATE_API_BASE", "http://127.0.0.1:1")]);
        assert_eq!(overridden.api_base, "http://127.0.0.1:1");
        assert_eq!(overridden.github_token, None);
    }

    fn release(tag: &str, prerelease: bool, body: &str) -> Value {
        release_at(tag, prerelease, body, MASTER)
    }

    fn release_at(tag: &str, prerelease: bool, body: &str, target_commitish: &str) -> Value {
        json!({
            "tag_name": tag,
            "html_url": format!("https://github.com/{REPO}/releases/tag/{tag}"),
            "target_commitish": target_commitish,
            "body": body,
            "assets": [],
            "prerelease": prerelease,
        })
    }

    fn bulleted(hash: &str) -> String {
        format!("Changes:\n\n- [{hash}](https://github.com/x/y/commit/{hash}) feat: thing\n")
    }

    /// The full SHA CI passes to `gh release create --target`.
    fn full_sha(prefix: &str) -> String {
        format!("{prefix}{}", "0".repeat(40 - prefix.len()))
    }

    async fn serve(releases: Vec<Value>) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/repos/{REPO}/releases")))
            .and(query_param("per_page", "100"))
            .respond_with(ResponseTemplate::new(200).set_body_json(releases))
            .mount(&server)
            .await;
        server
    }

    fn check(server: &MockServer, channel: &str, version: &str, commit: &str) -> UpdateCheck {
        UpdateCheck {
            api_base: server.uri(),
            github_token: None,
            channel: channel.to_owned(),
            version: version.to_owned(),
            commit: commit.to_owned(),
        }
    }

    #[tokio::test]
    async fn a_supplied_token_authenticates_the_release_lookup() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/repos/{REPO}/releases")))
            .and(header("authorization", "Bearer test-update-token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(vec![release("v4.2.0", false, "")]),
            )
            .expect(1)
            .mount(&server)
            .await;
        let check = UpdateCheck {
            github_token: Some("test-update-token".to_owned()),
            ..check(&server, "stable", "4.1.0", "abc1234")
        };

        let newer = check_for_update(&check).await.unwrap().unwrap();

        assert_eq!(newer.version, "4.2.0");
    }

    #[tokio::test]
    async fn a_newer_stable_release_is_reported_with_its_link() {
        let server = serve(vec![
            release("v4.0.0", false, ""),
            release("v4.2.0", false, ""),
            release("v4.1.0", false, ""),
        ])
        .await;

        let newer = check_for_update(&check(&server, "stable", "4.1.0", "abc1234"))
            .await
            .expect("lookup succeeds");

        assert_eq!(
            newer,
            Some(NewerRelease {
                version: "4.2.0".to_owned(),
                html_url: format!("https://github.com/{REPO}/releases/tag/v4.2.0"),
            })
        );
    }

    #[tokio::test]
    async fn an_equal_or_older_stable_release_is_not_newer() {
        let server = serve(vec![
            release("v4.0.0", false, ""),
            release("v3.9.0", false, ""),
        ])
        .await;

        let equal = check_for_update(&check(&server, "stable", "4.0.0", "abc1234")).await;
        let ahead = check_for_update(&check(&server, "stable", "4.1.0", "abc1234")).await;

        assert_eq!(equal.expect("lookup succeeds"), None);
        assert_eq!(ahead.expect("lookup succeeds"), None);
    }

    #[tokio::test]
    async fn prereleases_and_branch_tags_do_not_count_for_the_stable_channel() {
        let server = serve(vec![
            release("v4.0.0", false, ""),
            release("v9.0.0", true, ""),
            release_at("preview", true, "", &full_sha("1234567")),
            release("stable", true, ""),
        ])
        .await;

        let newer = check_for_update(&check(&server, "stable", "4.0.0", "abc1234")).await;

        assert_eq!(newer.expect("lookup succeeds"), None);
    }

    #[tokio::test]
    async fn a_preview_release_built_from_another_commit_is_newer() {
        let server = serve(vec![
            release("v4.0.0", false, ""),
            release_at("preview", true, "", &full_sha("1234567")),
        ])
        .await;

        let newer = check_for_update(&check(&server, "preview", "4.0.0", "abc1234"))
            .await
            .expect("lookup succeeds")
            .expect("a different commit is newer");

        assert_eq!(newer.version, "preview (1234567)");
        assert_eq!(
            newer.html_url,
            format!("https://github.com/{REPO}/releases/tag/preview")
        );
    }

    #[tokio::test]
    async fn a_preview_release_built_from_the_running_commit_is_not_newer() {
        let server = serve(vec![release_at("preview", true, "", &full_sha("1234567"))]).await;

        let newer = check_for_update(&check(&server, "preview", "4.0.0", "1234567")).await;

        assert_eq!(newer.expect("lookup succeeds"), None);
    }

    #[tokio::test]
    async fn the_running_commit_matches_whatever_abbreviation_length_it_was_built_with() {
        let server = serve(vec![release_at("preview", true, "", &full_sha("1234567a"))]).await;

        let seven = check_for_update(&check(&server, "preview", "4.0.0", "1234567")).await;
        let eight = check_for_update(&check(&server, "preview", "4.0.0", "1234567a")).await;

        assert_eq!(seven.expect("lookup succeeds"), None);
        assert_eq!(eight.expect("lookup succeeds"), None);
    }

    #[tokio::test]
    async fn the_notes_listing_the_parent_of_a_version_bump_do_not_make_the_build_newer() {
        // The notes omit `chore(release):` commits, so a build made at the bump commit finds its
        // parent's hash there; the release's target is still the build's own commit.
        let server = serve(vec![release_at(
            "preview",
            true,
            &bulleted("131bd10"),
            &full_sha("f78155c"),
        )])
        .await;

        let newer = check_for_update(&check(&server, "preview", "4.0.0", "f78155c")).await;

        assert_eq!(newer.expect("lookup succeeds"), None);
    }

    #[tokio::test]
    async fn a_branch_channel_follows_the_release_tagged_with_its_name() {
        let server = serve(vec![
            release_at("preview", true, "", &full_sha("1111111")),
            release_at("feat/foo", true, "", &full_sha("2222222")),
        ])
        .await;

        let newer = check_for_update(&check(&server, "feat/foo", "4.0.0", "abc1234"))
            .await
            .expect("lookup succeeds")
            .expect("a different commit is newer");

        assert_eq!(newer.version, "feat/foo (2222222)");
    }

    #[tokio::test]
    async fn a_channel_with_no_published_release_has_nothing_newer() {
        let server = serve(vec![release("v4.0.0", false, "")]).await;

        let newer = check_for_update(&check(&server, "preview", "4.0.0", "abc1234")).await;

        assert_eq!(newer.expect("lookup succeeds"), None);
    }

    #[tokio::test]
    async fn a_channel_release_targeting_a_branch_name_is_not_reported() {
        let server = serve(vec![release_at(
            "preview",
            true,
            &bulleted("1234567"),
            MASTER,
        )])
        .await;

        let newer = check_for_update(&check(&server, "preview", "4.0.0", "abc1234")).await;

        assert_eq!(newer.expect("lookup succeeds"), None);
    }

    #[test]
    fn comparing_a_commit_to_a_release_distinguishes_same_different_and_unknown() {
        let parsed = |target: &str| -> Release {
            serde_json::from_value(release_at("preview", true, "", target)).expect("release parses")
        };
        let target = parsed(&full_sha("1234567"));

        assert_eq!(compare_commit("1234567", &target), CommitComparison::Same);
        assert_eq!(
            compare_commit("7654321", &target),
            CommitComparison::Different
        );
        assert_eq!(
            compare_commit("unknown", &target),
            CommitComparison::Unknown
        );
        assert_eq!(compare_commit("", &target), CommitComparison::Unknown);
        assert_eq!(
            compare_commit("1234567", &parsed(MASTER)),
            CommitComparison::Unknown
        );
    }

    #[tokio::test]
    async fn a_stable_build_with_an_unparseable_version_is_an_error() {
        let server = serve(vec![release("v4.0.0", false, "")]).await;

        let result = check_for_update(&check(&server, "stable", "not-a-version", "abc1234")).await;

        assert!(matches!(
            result,
            Err(UpdateCheckError::InvalidRunningVersion { .. })
        ));
    }

    #[tokio::test]
    async fn an_error_response_returns_the_request_url_status_and_body_excerpt() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;

        let result = check_for_update(&check(&server, "stable", "4.0.0", "abc1234")).await;

        let Err(UpdateCheckError::HttpStatus {
            url,
            status,
            body_excerpt,
            ..
        }) = result
        else {
            panic!("expected an HTTP status error, got {result:?}");
        };
        assert_eq!(url, format!("{}/repos/{REPO}/releases", server.uri()));
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body_excerpt, "boom");
    }

    #[tokio::test]
    async fn a_failed_lookup_names_its_url_without_the_login() {
        let client = build_client(None).unwrap();

        let error = fetch_releases(&client, "http://ann:hunter2@127.0.0.1:1")
            .await
            .err()
            .expect("nothing listens there");

        let shown = format!("{} {error:?}", error_chain(&error));
        assert!(shown.contains("http://127.0.0.1:1/repos/"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    #[tokio::test]
    async fn a_developer_build_makes_no_request() {
        let server = MockServer::start().await;

        let newer = check_for_update(&check(&server, DEV_CHANNEL, "4.0.0", "abc1234")).await;

        assert_eq!(newer.expect("no lookup is attempted"), None);
        let received = server
            .received_requests()
            .await
            .expect("requests are recorded");
        assert!(received.is_empty(), "unexpected requests: {received:?}");
    }

    #[test]
    fn parse_version_tag_strips_v_prefix() {
        let v = parse_version_tag("v2.6.0").expect("a version tag");
        assert_eq!((v.major, v.minor, v.patch), (2, 6, 0));
    }

    #[test]
    fn parse_version_tag_rejects_branch_names() {
        assert!(parse_version_tag("feat/foo").is_none());
        assert!(parse_version_tag("vfoo").is_none());
        assert!(parse_version_tag("2.6.0").is_none());
        assert!(parse_version_tag("stable").is_none());
    }

    #[test]
    fn parse_release_hash_reads_first_bulleted_link() {
        let body = "Changes this release:\n\n\
                    - [f7be246](https://github.com/x/y/commit/f7be2465) feat: thing\n\
                    - [acfc73e](https://github.com/x/y/commit/acfc73ef) chore: other\n";
        assert_eq!(parse_release_hash(body), Some("f7be246"));
    }

    #[test]
    fn parse_release_hash_rejects_non_hex_bracket_content() {
        let body = "- [not-a-hash](https://example.com) nope\n";
        assert_eq!(parse_release_hash(body), None);
    }

    #[test]
    fn parse_release_hash_returns_none_for_old_commit_prefix_format() {
        let body = "Commit `abcdef1` at `2026-01-01`\n\n```\nmsg\n```\n";
        assert_eq!(parse_release_hash(body), None);
    }

    #[test]
    fn parse_release_hash_returns_none_for_empty_body() {
        assert_eq!(parse_release_hash(""), None);
    }
}
