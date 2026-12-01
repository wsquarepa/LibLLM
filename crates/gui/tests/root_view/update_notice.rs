//! The update check and the offer of a newer release next to Settings.

use adamantine_app::data_dir::{DEV_CHANNEL, set_up_plaintext};
use adamantine_app::update_check::{NewerRelease, REPO, UpdateCheck};
use adamantine_gui::app_view::{AppView, ToggleSidebar, UpdateStatus};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::sidebar::{
    DISMISS_UPDATE_SELECTOR, OPEN_RELEASE_PAGE_SELECTOR, SETTINGS_BUTTON_SELECTOR,
    UPDATE_BUTTON_SELECTOR, UPDATE_POPOVER_SELECTOR,
};
use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::*;

fn mock_releases(runtime: &Runtime, status: u16, releases: serde_json::Value) -> MockServer {
    runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/repos/{REPO}/releases")))
            .respond_with(ResponseTemplate::new(status).set_body_json(releases))
            .mount(&server)
            .await;
        server
    })
}

fn stable_release(version: &str) -> serde_json::Value {
    json!({
        "tag_name": format!("v{version}"),
        "html_url": release_url(version),
        "target_commitish": "master",
        "body": "",
        "assets": [],
        "prerelease": false,
    })
}

fn release_url(version: &str) -> String {
    format!("https://github.com/{REPO}/releases/tag/v{version}")
}

fn stable_check(server: &MockServer, running: &str) -> UpdateCheck {
    UpdateCheck {
        api_base: server.uri(),
        github_token: None,
        channel: "stable".to_owned(),
        version: running.to_owned(),
        commit: "abc1234".to_owned(),
    }
}

fn open_checking_view(
    cx: &mut TestAppContext,
    update_check: UpdateCheck,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let startup = launch::acquire(&Target::explicit(adamantine_config::data_dir()));
    let (window, view) = open_app_checking(cx, saved_config(), startup, update_check);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| {
            !matches!(
                view.update_status(),
                UpdateStatus::NotStarted | UpdateStatus::Checking
            )
        })
    });
    (window, view, visual)
}

fn request_count(runtime: &Runtime, server: &MockServer) -> usize {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .len()
}

#[gpui::test]
async fn a_newer_release_offers_an_update_next_to_settings(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(
        &runtime,
        200,
        json!([stable_release("4.0.0"), stable_release("4.1.0")]),
    );
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path()).unwrap();

    let (_, view, mut visual) = open_checking_view(cx, stable_check(&server, "4.0.0"));

    let status = view.read_with(&visual, |view, _| view.update_status().clone());
    assert_eq!(
        status,
        UpdateStatus::Newer(NewerRelease {
            version: "4.1.0".to_owned(),
            html_url: release_url("4.1.0"),
        })
    );
    let settings = rendered(&mut visual, SETTINGS_BUTTON_SELECTOR).unwrap();
    let update = rendered(&mut visual, UPDATE_BUTTON_SELECTOR).unwrap();
    assert_eq!(settings.center().y, update.center().y);
    assert!(settings.right() <= update.left());
    assert_eq!(rendered(&mut visual, UPDATE_POPOVER_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    assert_eq!(request_count(&runtime, &server), 1);
}

#[gpui::test]
async fn the_update_popover_opens_the_release_page_and_dismisses_only_that_release(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(&runtime, 200, json!([stable_release("4.1.0")]));
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path()).unwrap();
    let (window, view, mut visual) = open_checking_view(cx, stable_check(&server, "4.0.0"));

    click(&mut visual, UPDATE_BUTTON_SELECTOR);
    let popover = rendered(&mut visual, UPDATE_POPOVER_SELECTOR).unwrap();
    let update = rendered(&mut visual, UPDATE_BUTTON_SELECTOR).unwrap();
    assert!(popover.bottom() <= update.top());
    click(&mut visual, OPEN_RELEASE_PAGE_SELECTOR);
    assert_eq!(visual.opened_url(), Some(release_url("4.1.0")));
    assert_eq!(rendered(&mut visual, UPDATE_POPOVER_SELECTOR), None);

    click(&mut visual, UPDATE_BUTTON_SELECTOR);
    click(&mut visual, DISMISS_UPDATE_SELECTOR);

    assert_eq!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR), None);
    assert_eq!(rendered(&mut visual, UPDATE_POPOVER_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    close_app(window, view, visual, cx);

    let (window, view, mut visual) = open_checking_view(cx, stable_check(&server, "4.0.0"));
    assert_eq!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR), None);
    close_app(window, view, visual, cx);

    let next_release = mock_releases(&runtime, 200, json!([stable_release("4.2.0")]));
    let (_, _, mut visual) = open_checking_view(cx, stable_check(&next_release, "4.0.0"));
    assert!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR).is_some());
}

/// A prerelease CI publishes under a channel tag, built from the commit starting with `commit`.
fn channel_release(tag: &str, commit: &str) -> serde_json::Value {
    json!({
        "tag_name": tag,
        "html_url": channel_url(tag),
        "target_commitish": format!("{commit}{}", "0".repeat(40 - commit.len())),
        "body": "",
        "assets": [],
        "prerelease": true,
    })
}

fn channel_url(tag: &str) -> String {
    format!("https://github.com/{REPO}/releases/tag/{tag}")
}

/// Runs the update check of a build from commit `abc1234` on `channel` against releases of both
/// channels and a stable one, and checks that the offer is the release of `channel`.
fn a_channel_build_is_offered_its_own_channel(
    cx: &mut TestAppContext,
    channel: &str,
    offered: &str,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(
        &runtime,
        200,
        json!([
            stable_release("9.9.9"),
            channel_release("preview", "1111111"),
            channel_release("feat/foo", "2222222"),
        ]),
    );
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path())
        .expect("plaintext database is created");
    let check = UpdateCheck {
        channel: channel.to_owned(),
        ..stable_check(&server, "4.0.0")
    };

    let (_, view, mut visual) = open_checking_view(cx, check);

    assert_eq!(
        view.read_with(&visual, |view, _| view.update_status().clone()),
        UpdateStatus::Newer(NewerRelease {
            version: offered.to_owned(),
            html_url: channel_url(channel),
        })
    );
    click(&mut visual, UPDATE_BUTTON_SELECTOR);
    click(&mut visual, OPEN_RELEASE_PAGE_SELECTOR);
    assert_eq!(visual.opened_url(), Some(channel_url(channel)));
    assert_eq!(request_count(&runtime, &server), 1);
}

#[gpui::test]
async fn a_preview_build_is_offered_the_newer_preview(cx: &mut TestAppContext) {
    a_channel_build_is_offered_its_own_channel(cx, "preview", "preview (1111111)");
}

#[gpui::test]
async fn a_branch_build_is_offered_the_newer_release_of_its_branch(cx: &mut TestAppContext) {
    a_channel_build_is_offered_its_own_channel(cx, "feat/foo", "feat/foo (2222222)");
}

#[gpui::test]
async fn a_preview_build_from_the_released_commit_is_offered_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(
        &runtime,
        200,
        json!([channel_release("preview", "abc1234")]),
    );
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path()).unwrap();
    let check = UpdateCheck {
        channel: "preview".to_owned(),
        ..stable_check(&server, "4.0.0")
    };

    let (_, view, mut visual) = open_checking_view(cx, check);

    assert_eq!(
        view.read_with(&visual, |view, _| view.update_status().clone()),
        UpdateStatus::UpToDate
    );
    assert_eq!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR), None);
}

#[gpui::test]
async fn an_equal_or_older_release_shows_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(
        &runtime,
        200,
        json!([stable_release("4.0.0"), stable_release("3.9.0")]),
    );
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path()).unwrap();

    let (_, view, mut visual) = open_checking_view(cx, stable_check(&server, "4.0.0"));

    assert_eq!(
        view.read_with(&visual, |view, _| view.update_status().clone()),
        UpdateStatus::UpToDate
    );
    assert_eq!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR), None);
    assert_eq!(request_count(&runtime, &server), 1);
}

#[gpui::test]
async fn a_failed_check_shows_nothing_and_the_app_keeps_working(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(&runtime, 500, json!({ "message": "boom" }));
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path()).unwrap();

    let (_, view, mut visual) = open_checking_view(cx, stable_check(&server, "4.0.0"));

    assert_eq!(
        view.read_with(&visual, |view, _| view.update_status().clone()),
        UpdateStatus::Failed
    );
    assert_eq!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    visual.dispatch_action(ToggleSidebar);
    visual.run_until_parked();
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
}

#[gpui::test]
async fn a_developer_build_does_not_look_for_a_release(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = mock_releases(&runtime, 200, json!([stable_release("9.0.0")]));
    let _data_dir = isolated_data_dir();
    set_up_plaintext(adamantine_config::data_dir().as_path()).unwrap();
    let developer_build = UpdateCheck {
        channel: DEV_CHANNEL.to_owned(),
        ..stable_check(&server, "4.0.0")
    };

    let (_, view, mut visual) = open_checking_view(cx, developer_build);

    assert_eq!(rendered(&mut visual, UPDATE_BUTTON_SELECTOR), None);
    assert_eq!(
        view.read_with(&visual, |view, _| view.update_status().clone()),
        UpdateStatus::UpToDate
    );
    assert_eq!(request_count(&runtime, &server), 0);
}
