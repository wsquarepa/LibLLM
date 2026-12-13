//! Release assets as both `admc update` and the legacy migration utility download use them.

use std::path::Path;
use std::time::Instant;

use adamantine_app::update_check::{Asset, Release};
use anyhow::{Context, Result};
use reqwest::Client;

use super::TARGET;

/// The asset of `release` that holds `program` built for this platform, if the release has one.
pub(crate) fn release_asset<'a>(release: &'a Release, program: &str) -> Option<&'a Asset> {
    let expected_name = format!("{program}-{TARGET}{}", std::env::consts::EXE_SUFFIX);
    release.assets.iter().find(|a| a.name == expected_name)
}

/// Downloads `asset` and returns its bytes. `what` names it in error messages.
///
/// # Errors
///
/// Fails when the request cannot be made or the body cannot be read, and when the server answers
/// with a status other than success; that error carries the status and the response body.
pub(crate) async fn download_asset(client: &Client, asset: &Asset, what: &str) -> Result<Vec<u8>> {
    let start = Instant::now();
    let response = client
        .get(&asset.url)
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .send()
        .await
        .with_context(|| format!("failed to download {what}"))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        tracing::warn!(
            asset = asset.name.as_str(),
            result = "error",
            status = status.as_u16(),
            body_bytes = body.len(),
            elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
            "update.download"
        );
        anyhow::bail!("download failed with status {status}: {body}");
    }

    let bytes = response
        .bytes()
        .await
        .context("failed to read download body")?
        .to_vec();
    tracing::info!(
        asset = asset.name.as_str(),
        result = "ok",
        bytes = bytes.len(),
        elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
        "update.download"
    );
    Ok(bytes)
}

/// Writes `bytes` to `path` and makes the file executable where the platform has such a mode.
/// `what` names the file in error messages. Errors when the file cannot be written or its mode
/// cannot be set, which can leave a part of it at `path`.
pub(crate) fn write_executable(path: &Path, bytes: &[u8], what: &str) -> Result<()> {
    std::fs::write(path, bytes).with_context(|| format!("failed to write {what}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .context("failed to set executable permissions")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn asset_on(server: &MockServer) -> Asset {
        Asset {
            name: "admc-test".to_owned(),
            url: format!("{}/asset", server.uri()),
        }
    }

    #[tokio::test]
    async fn a_download_returns_the_body_of_the_asset() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/asset"))
            .and(header("accept", "application/octet-stream"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"\x7fELF binary".to_vec()))
            .mount(&server)
            .await;

        let bytes = download_asset(
            &adamantine_app::update_check::build_client(None).expect("client"),
            &asset_on(&server),
            "binary",
        )
        .await
        .expect("the download succeeds");

        assert_eq!(bytes, b"\x7fELF binary");
    }

    #[tokio::test]
    async fn a_refused_download_reports_the_status_and_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(403).set_body_string("rate limited"))
            .mount(&server)
            .await;

        let error = download_asset(
            &adamantine_app::update_check::build_client(None).expect("client"),
            &asset_on(&server),
            "binary",
        )
        .await
        .expect_err("a 403 fails the download");

        let message = format!("{error:#}");
        assert!(message.contains("403"), "{message}");
        assert!(message.contains("rate limited"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn a_written_file_replaces_the_old_one_and_is_executable() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("migrate");
        std::fs::write(&file, b"old").expect("an existing file");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("mode");

        write_executable(&file, b"new", "utility").expect("written");

        assert_eq!(std::fs::read(&file).expect("read"), b"new");
        let mode = std::fs::metadata(&file)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn the_asset_is_picked_by_program_and_platform() {
        let release: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v4.0.0",
            "html_url": "https://example.com/release",
            "target_commitish": "master",
            "body": null,
            "assets": [
                {"name": format!("migrate-{TARGET}{}", std::env::consts::EXE_SUFFIX), "url": "u1"},
                {"name": format!("admc-{TARGET}{}", std::env::consts::EXE_SUFFIX), "url": "u2"},
            ],
        }))
        .expect("release parses");

        assert_eq!(
            release_asset(&release, "admc").map(|a| a.url.as_str()),
            Some("u2")
        );
        assert_eq!(
            release_asset(&release, "migrate").map(|a| a.url.as_str()),
            Some("u1")
        );
        assert!(release_asset(&release, "other").is_none());
    }
}
