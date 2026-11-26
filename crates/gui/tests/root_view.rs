//! Seam 3: the GUI root view under GPUI's headless test context, against a mocked completions
//! server. Proves a tokio-based future from the application crate runs under the GUI's runtime
//! integration and that the view state reflects its result.
#![expect(
    clippy::expect_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use adamantine_core::config::{Auth, Config, ThemeMode};
use adamantine_gui::app_view::{
    AppView, BackendState, ModelStatus, TOGGLE_INSPECTOR_KEYS, TOGGLE_SIDEBAR_KEYS,
    ToggleInspector, ToggleSidebar,
};
use adamantine_gui::panes::{CHAT_SELECTOR, INSPECTOR_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::startup::{APP_ID, WINDOW_TITLE, init, open_main_window, window_options};
use adamantine_protocol::client::ApiClient;
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    WindowHandle, point, px, size,
};
use gpui_component::{Root, Theme, ThemeMode as ToolkitThemeMode};
use serde_json::json;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Points the config crate at a fresh data directory for this test's thread, so the view writes
/// its settings there and never into the real one.
fn isolated_data_dir() -> TempDir {
    let dir = tempfile::tempdir().expect("temp data dir");
    adamantine_config::set_data_dir(dir.path().to_path_buf()).expect("data dir override is set");
    dir
}

fn open_app(cx: &mut TestAppContext, config: Config) -> (WindowHandle<Root>, Entity<AppView>) {
    cx.update(|cx| init(cx).expect("GUI initialises"));
    let window = cx
        .update(|cx| open_main_window(cx, config))
        .expect("main window opens");
    let view = window
        .read_with(cx, |root: &Root, _| {
            root.view()
                .clone()
                .downcast::<AppView>()
                .expect("root hosts the app view")
        })
        .expect("window is open");
    (window, view)
}

const MOCK_MODEL: &str = "mock-model";
const MOCK_CONTEXT_SIZE: usize = 4096;

/// Starts the mock on a runtime the test owns: wiremock needs a tokio reactor, which GPUI's test
/// executor does not provide. The runtime must outlive the test so the server keeps serving.
fn start_mock_backend(runtime: &Runtime) -> MockServer {
    runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": MOCK_MODEL }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "default_generation_settings": { "n_ctx": MOCK_CONTEXT_SIZE }
            })))
            .mount(&server)
            .await;
        server
    })
}

#[gpui::test]
async fn root_view_reflects_mocked_backend(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
    cx.executor().allow_parking();

    let _data_dir = isolated_data_dir();
    let (_window, view) = open_app(cx, Config::default());
    assert_eq!(
        view.read_with(cx, |view, _| view.backend().clone()),
        BackendState::default()
    );

    let probe = view.update(cx, |view, cx| view.probe_backend(client, cx));
    probe.await;

    let backend = view.read_with(cx, |view, _| view.backend().clone());
    assert_eq!(backend.model, ModelStatus::Ready(MOCK_MODEL.to_owned()));
    assert_eq!(backend.context_size, Some(MOCK_CONTEXT_SIZE));
}

#[gpui::test]
async fn root_view_reports_unreachable_backend(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
    cx.executor().allow_parking();

    let _data_dir = isolated_data_dir();
    let (_window, view) = open_app(cx, Config::default());

    view.update(cx, |view, cx| view.probe_backend(client, cx))
        .await;

    let backend = view.read_with(cx, |view, _| view.backend().clone());
    assert!(
        matches!(backend.model, ModelStatus::Failed(_)),
        "unexpected model status: {:?}",
        backend.model
    );
    assert_eq!(backend.context_size, None);
}

#[gpui::test]
fn window_declares_title_and_app_id(cx: &mut TestAppContext) {
    let options = cx.update(|cx| window_options(&Config::default().window, cx));
    assert_eq!(options.app_id.as_deref(), Some(APP_ID));
    assert_eq!(APP_ID, "dev.wsquarepa.Adamantine");
    let title = options.titlebar.and_then(|titlebar| titlebar.title);
    assert_eq!(title.as_deref(), Some(WINDOW_TITLE));
    assert_eq!(WINDOW_TITLE, "Adamantine Chat");
}

fn saved_config() -> Config {
    adamantine_config::load().expect("saved config loads")
}

fn open_visual_app(
    cx: &mut TestAppContext,
    config: Config,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let (window, view) = open_app(cx, config);
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (window, view, visual)
}

fn rendered(visual: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    visual.debug_bounds(selector)
}

#[gpui::test]
async fn the_three_panes_render_left_to_right(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_visual_app(cx, Config::default());

    let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    let inspector = rendered(&mut visual, INSPECTOR_SELECTOR).expect("the inspector renders");

    assert!(sidebar.origin.x < chat.origin.x && chat.origin.x < inspector.origin.x);
    assert_eq!(sidebar.size.width, px(260.));
    assert_eq!(inspector.size.width, px(320.));
    assert!(chat.size.width > px(0.));
}

#[gpui::test]
async fn collapsing_the_sidebar_hides_it_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_visual_app(cx, Config::default());
    let chat_before = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");

    visual.dispatch_action(ToggleSidebar);
    visual.run_until_parked();

    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    assert!(rendered(&mut visual, INSPECTOR_SELECTOR).is_some());
    let chat_after = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    assert!(chat_after.size.width > chat_before.size.width);
    let saved = saved_config().window;
    assert!(saved.sidebar_collapsed);
    assert!(!saved.inspector_collapsed);

    visual.dispatch_action(ToggleSidebar);
    visual.run_until_parked();

    assert!(!view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    assert!(!saved_config().window.sidebar_collapsed);
}

#[gpui::test]
async fn collapsing_the_inspector_hides_it_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_visual_app(cx, Config::default());

    visual.dispatch_action(ToggleInspector);
    visual.run_until_parked();

    assert!(view.read_with(&visual, |view, _| view.inspector_collapsed()));
    assert_eq!(rendered(&mut visual, INSPECTOR_SELECTOR), None);
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    let saved = saved_config().window;
    assert!(saved.inspector_collapsed);
    assert!(!saved.sidebar_collapsed);
}

#[gpui::test]
async fn pane_toggles_are_bound_to_keys(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());

    cx.simulate_keystrokes(window.into(), TOGGLE_SIDEBAR_KEYS);
    assert!(view.read_with(cx, |view, _| view.sidebar_collapsed()));

    cx.simulate_keystrokes(window.into(), TOGGLE_INSPECTOR_KEYS);
    assert!(view.read_with(cx, |view, _| view.inspector_collapsed()));
}

#[gpui::test]
async fn saved_collapsed_panes_are_restored_on_launch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    config.window.inspector_collapsed = true;

    let (_window, view, mut visual) = open_visual_app(cx, config);

    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert!(view.read_with(&visual, |view, _| view.inspector_collapsed()));
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    assert_eq!(rendered(&mut visual, INSPECTOR_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
}

#[gpui::test]
async fn resizing_the_window_saves_the_geometry_once_it_settles(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());

    cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
    cx.simulate_window_resize(window.into(), size(px(1100.), px(720.)));
    assert!(
        !adamantine_config::config_path().exists(),
        "geometry is written after the debounce, not on every resize"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();

    let saved = saved_config().window;
    assert_eq!((saved.width, saved.height), (1100.0, 720.0));
}

#[gpui::test]
async fn dragging_a_divider_saves_the_pane_width(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let divider = point(px(260.), px(300.));

    cx.simulate_mouse_down(divider, MouseButton::Left, Modifiers::none());
    for x in [270., 300., 330.] {
        cx.simulate_mouse_move(point(px(x), px(300.)), MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(
        point(px(330.), px(300.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();

    assert_eq!(saved_config().window.sidebar_width, 330.0);
}

fn set_theme_mode(
    cx: &mut TestAppContext,
    window: WindowHandle<Root>,
    view: &Entity<AppView>,
    mode: ThemeMode,
) {
    window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| view.set_theme_mode(mode, window, cx));
        })
        .expect("window is open");
}

fn active_theme(cx: &mut TestAppContext) -> ToolkitThemeMode {
    cx.update(|cx| Theme::global(cx).mode)
}

#[gpui::test]
async fn switching_the_theme_mode_switches_the_active_theme_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());

    set_theme_mode(cx, window, &view, ThemeMode::Dark);
    assert_eq!(active_theme(cx), ToolkitThemeMode::Dark);
    assert_eq!(saved_config().appearance.theme_mode, ThemeMode::Dark);

    set_theme_mode(cx, window, &view, ThemeMode::Light);
    assert_eq!(active_theme(cx), ToolkitThemeMode::Light);
    assert_eq!(saved_config().appearance.theme_mode, ThemeMode::Light);
}

#[gpui::test]
async fn saved_theme_mode_is_applied_on_launch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme_mode = ThemeMode::Dark;

    let (_window, _view) = open_app(cx, config);

    assert_eq!(active_theme(cx), ToolkitThemeMode::Dark);
}

#[gpui::test]
async fn system_mode_adopts_the_window_appearance(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());
    set_theme_mode(cx, window, &view, ThemeMode::Dark);

    set_theme_mode(cx, window, &view, ThemeMode::System);

    // The headless platform's windows report a light appearance.
    assert_eq!(active_theme(cx), ToolkitThemeMode::Light);
    assert_eq!(saved_config().appearance.theme_mode, ThemeMode::System);
}

const HAND_EDITED_API_URL: &str = "http://hand-edited.test/v1";

fn hand_edit_api_url() {
    std::fs::write(
        adamantine_config::config_path(),
        format!("api_url = \"{HAND_EDITED_API_URL}\"\n"),
    )
    .expect("config.toml is writable");
}

#[gpui::test]
async fn saving_a_pane_toggle_keeps_edits_made_to_other_sections_while_running(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    hand_edit_api_url();

    cx.dispatch_action(window.into(), ToggleSidebar);

    let saved = saved_config();
    assert!(saved.window.sidebar_collapsed);
    assert_eq!(saved.api_url.as_deref(), Some(HAND_EDITED_API_URL));
}

#[gpui::test]
async fn saving_geometry_keeps_edits_made_to_other_sections_while_running(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    hand_edit_api_url();

    cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();

    let saved = saved_config();
    assert_eq!(saved.window.width, 1000.0);
    assert_eq!(saved.api_url.as_deref(), Some(HAND_EDITED_API_URL));
}

#[gpui::test]
async fn a_config_file_broken_while_running_is_not_overwritten(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());
    let broken = "tls_skip_verify = nope\n";
    std::fs::write(adamantine_config::config_path(), broken).expect("config.toml is writable");

    cx.dispatch_action(window.into(), ToggleSidebar);

    assert!(view.read_with(cx, |view, _| view.sidebar_collapsed()));
    assert_eq!(
        std::fs::read_to_string(adamantine_config::config_path()).expect("config.toml is readable"),
        broken
    );
}
