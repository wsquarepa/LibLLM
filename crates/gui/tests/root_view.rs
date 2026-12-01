//! Seam 3: the GUI root view under GPUI's headless test context, against a mocked completions
//! server. Proves a tokio-based future from the application crate runs under the GUI's runtime
//! integration and that the view state reflects its result.
#![expect(
    clippy::expect_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use adamantine_app::backup_points::back_up_now;
use adamantine_app::backup_rebuild::PRE_REBUILD_COPY;
use adamantine_app::backup_verify::VerifyScope;
use adamantine_app::chat::{Clock, system_clock};
use adamantine_app::data_dir::{
    DEV_CHANNEL, DataDirState, read_salt, set_up_passkey, set_up_plaintext,
};
use adamantine_app::data_operation::DataOperation;
use adamantine_app::display::DisplaySettings;
use adamantine_app::import::{CollisionChoice, ImportKind};
use adamantine_app::presets::PresetKind;
use adamantine_app::probes::ConnectionReport;
use adamantine_app::remembered_device::{
    self, CredentialStore, CredentialStoreError, InMemoryCredentialStore,
};
use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{self, NewChat, SessionSummary};
use adamantine_app::settings::{Environment, RetentionNumber};
use adamantine_app::update_check::{NewerRelease, REPO, UpdateCheck};
use adamantine_app::writer_lock::{WriterLock, WriterLockError};
use adamantine_core::commands::COMMANDS;
use adamantine_core::config::{
    Auth, AuthKind, BackupConfig, ComposerConfig, Config, MessagesConfig, SummarizationConfig,
    ThemeMode,
};
use adamantine_core::preset::{
    DEEPSEEK_REASONING_PRESET_ID, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID,
    OFF_REASONING_PRESET_ID, builtin_instruct_presets,
};
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{
    AppView, BACKUP_INDEX_SETTINGS_SELECTOR, BackendState, FEEDBACK_DETAILS_SELECTOR,
    FEEDBACK_REPORT_SELECTOR, FeedbackText, ForgetThisDevice, LOAN_PROGRESS_SELECTOR, ModelStatus,
    OPEN_COMMAND_DRAWER_KEYS, OPEN_SETTINGS_KEYS, REMEMBERED_DEVICE_SETTINGS_SELECTOR, Screen,
    TOGGLE_SIDEBAR_KEYS, ToggleSidebar, UpdateStatus, observe_feedback_text,
};
use adamantine_gui::chain_passkey_dialog::{CHAIN_PASSKEY_CHECK_SELECTOR, ChainPasskeyEvent};
use adamantine_gui::chat_view::{
    BANNER_DISMISS_SELECTOR, CHAT_ERROR_SELECTOR, COMMAND_DRAWER_HEADING_SELECTOR,
    COMMAND_DRAWER_SELECTOR, COMMAND_NOTE_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR,
    CONTEXT_STRIP_SELECTOR, ChatView, DOCKED_BANNER_SELECTOR, DRAFT_BODY_SELECTOR,
    DRAFT_REASONING_BODY_SELECTOR, DRAFT_REASONING_TOGGLE_SELECTOR, DRAFT_SELECTOR,
    EDIT_SAVE_SELECTOR, EDITOR_SELECTOR, MESSAGE_LIST_SELECTOR, MessageHeader, RETRY_SELECTOR,
    REVIEW_SESSION_ROLES_SELECTOR, SAVE_UNSAVED_SELECTOR, SEND_HINT_SELECTOR, SEND_SELECTOR,
    STATUS_STOP_SELECTOR, STOP_SELECTOR, UNAVAILABLE_SELECTOR, UNSAVED_DRAFT_SELECTOR,
    WRITING_STATUS_SELECTOR, author_selector, body_selector, branch_indicator_selector,
    copy_selector, drawer_category_selector, drawer_row_selector, edit_selector, fork_selector,
    header_portrait_selector, message_selector, next_selector, previous_selector, raw_selector,
    raw_toggle_selector, reasoning_body_selector, reasoning_toggle_selector, retry_row_selector,
    shown_actions_selector, thought_brain_selector, thought_chevron_selector, timestamp_selector,
};
use adamantine_gui::composer_chips::{
    CHARACTER_CHIP_SELECTOR, CHECKED_CHOICE_SELECTOR, CHIP_MENU_SELECTOR, ChipKind, Chosen,
    ComposerChips, PERSONA_CHIP_SELECTOR, SAMPLING_CHIP_SELECTOR, SAMPLING_NEW_SELECTOR,
    character_option_selector, chip_chevron_selector, persona_option_selector,
    sampling_duplicate_selector, sampling_edit_selector, sampling_option_selector,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR, UNSAVED_CANCEL_SELECTOR,
    UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::import_view::{
    IMPORT_COMMIT_SELECTOR, IMPORT_DROP_OVERLAY_SELECTOR, IMPORT_VIEW_SELECTOR, ImportRow,
    ImportView, RowState, collision_option_selector, collision_select_selector,
    kind_option_selector, kind_select_selector,
};
use adamantine_gui::keyboard::{
    DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, NextItem, PANE_FOCUS_KEYS, SAVE_DRAFT_KEYS,
};
use adamantine_gui::launch::{self, Args, Startup, Target};
use adamantine_gui::library::{
    BACK_SELECTOR as LIBRARY_BACK_SELECTOR,
    CHANGE_PICTURE_SELECTOR as LIBRARY_CHANGE_PICTURE_SELECTOR,
    CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, DETAIL_SELECTOR as LIBRARY_DETAIL_SELECTOR,
    EDITOR_BACK_SELECTOR, EDITOR_CANCEL_SELECTOR, EDITOR_RESET_SELECTOR, EDITOR_SAVE_SELECTOR,
    EMPTY_NEW_SELECTOR, EMPTY_SELECTOR as LIBRARY_EMPTY_SELECTOR,
    FILTER_SELECTOR as LIBRARY_FILTER_SELECTOR,
    FIRST_MESSAGE_SELECTOR as LIBRARY_FIRST_MESSAGE_SELECTOR, IMPORT_BACK_SELECTOR,
    IMPORT_SELECTOR as LIBRARY_IMPORT_SELECTOR, Kind, LIBRARY_SELECTOR, Library,
    NEW_SELECTOR as LIBRARY_NEW_SELECTOR, PICTURE_ERROR_SELECTOR as LIBRARY_PICTURE_ERROR_SELECTOR,
    PRESET_DELETE_SELECTOR, PRESET_DUPLICATE_SELECTOR, PRESET_EDIT_SELECTOR,
    PRESET_RENAME_ERROR_SELECTOR, card_selector, parameter_selector, preset_row_selector,
    rail_count_selector, rail_selector, slider_selector,
};
use adamantine_gui::new_chat::{
    NEW_CHAT_WIZARD_SELECTOR, NewChatWizard, PersonaPick, WIZARD_BACK_SELECTOR,
    WIZARD_CLOSE_SELECTOR, WIZARD_DETAIL_SELECTOR, WIZARD_ERROR_SELECTOR, WIZARD_FILTER_SELECTOR,
    WIZARD_FIRST_MESSAGE_SELECTOR, WIZARD_FOOTER_SELECTOR, WIZARD_HEADER_SELECTOR,
    WIZARD_NEW_PRESET_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_NOTE_SELECTOR, WIZARD_PRESET_SELECTOR,
    WIZARD_SUMMARY_SELECTOR, new_chat_card_selector, new_chat_persona_selector,
    new_chat_preset_selector,
};
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::passkey_dialog::{
    CANCEL_PASSKEY_SELECTOR, CHANGE_PASSKEY_SELECTOR, PASSKEY_DIALOG_ERROR_SELECTOR,
    PASSKEY_DIALOG_SELECTOR,
};
use adamantine_gui::portrait_card::PICKED_BADGE_SELECTOR;
use adamantine_gui::restore_dialog::{
    RESTORE_CONFIRM_SELECTOR, RESTORE_PASSKEY_SELECTOR, RestoreDialog,
};
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_gui::screens::{
    ERROR_SELECTOR, FIRST_RUN_ERROR_SELECTOR, FIRST_RUN_SELECTOR, REMEMBER_NOTE,
    REMEMBER_NOTE_SELECTOR, REMEMBER_SELECTOR, ScreenEvent, TYPE_PASSKEY_SELECTOR,
    UNLOCK_ERROR_SELECTOR, UNLOCK_SELECTOR, WRONG_PASSKEY_MESSAGE,
};
use adamantine_gui::settings_modal::{
    AUTH_SELECTOR, BACK_UP_NOW_SELECTOR, BACKUPS_ENABLED_SELECTOR, BREADCRUMB_SELECTOR,
    CANCEL_OPERATION_SELECTOR, CLOSE_SELECTOR, ConnectionTest, EMPTY_SEARCH_SELECTOR,
    FORGET_DEVICE_SELECTOR, FULL_CHECK_SELECTOR, Field, INDEX_UNAVAILABLE_NOTE, NAV_SELECTOR,
    OPEN_PASSKEY_DIALOG_SELECTOR, REBUILD_INDEX_SELECTOR, REPLACE_DATABASE_SELECTOR, Row,
    SEARCH_SELECTOR, SEND_WITH_ENTER_SELECTOR, SETTINGS_BACK_SELECTOR, SETTINGS_SELECTOR,
    SHOW_THINKING_SELECTOR, SWITCH_AUTH_DIALOG_SELECTOR, Section, SettingsEvent, SettingsModal,
    TEST_CONNECTION_SELECTOR, THEME_SELECTOR, TLS_SELECTOR, VERIFY_SELECTOR, auth_mode_selector,
    backup_point_selector, check_with_passkey_selector, option_title_selector,
    preset_option_selector, preset_select_selector, restore_selector, retention_selector,
    section_selector, settings_row_selector, theme_mode_selector,
};
use adamantine_gui::sidebar::{
    CHATS_HEADING_SELECTOR, COLLAPSE_SIDEBAR_SELECTOR, DISMISS_UPDATE_SELECTOR,
    EMPTY_NEW_CHAT_SELECTOR, EXPAND_SIDEBAR_SELECTOR, LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR,
    OPEN_RELEASE_PAGE_SELECTOR, RENAME_INPUT_SELECTOR, SEARCH_FIELD_SELECTOR,
    SETTINGS_BUTTON_SELECTOR, SETTINGS_SPINNER_SELECTOR, UPDATE_BUTTON_SELECTOR,
    UPDATE_POPOVER_SELECTOR, WORDMARK_SELECTOR, age_selector, portrait_selector, preview_selector,
    row_selector, title_selector,
};
use adamantine_gui::startup::{
    APP_ID, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, ProcessInputs, WINDOW_TITLE, answer_quit_signal,
    init, open_main_window, window_options,
};
use adamantine_protocol::client::ApiClient;
use adamantine_storage::db::Database;
use gpui::AppContext as _;
use gpui::{
    Background, Bounds, ClipboardItem, Entity, ExternalPaths, FileDropEvent, Focusable as _,
    Global, Hsla, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, WindowHandle, point, px, size,
};
use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, MouseDownEvent, MouseUpEvent};
use gpui_component::{Root, Theme, ThemeMode as ToolkitThemeMode, WindowExt as _};
use serde_json::json;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use uuid::Uuid;
use wiremock::matchers::{basic_auth, header, method, path, query_param};
use wiremock::{Match, Mock, MockServer, ResponseTemplate};
use zeroize::Zeroizing;

/// Points the config crate at a fresh data directory for this test's thread, so the view writes
/// its settings there and never into the real one.
fn isolated_data_dir() -> TempDir {
    let dir = tempfile::tempdir().expect("temp data dir");
    adamantine_config::set_data_dir(dir.path().to_path_buf()).expect("data dir override is set");
    dir
}

/// A start-up whose directory is plaintext, so the view goes straight to the layout.
fn plaintext_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    set_up_plaintext(&dir).expect("plaintext database is created");
    launch::acquire(&Target::explicit(&dir))
}

fn open_app(cx: &mut TestAppContext, config: Config) -> (WindowHandle<Root>, Entity<AppView>) {
    open_app_with(cx, config, plaintext_startup())
}

/// A developer build, which never contacts the release API; the address is unreachable on
/// purpose so a stray request would show up as a failed check.
fn dev_update_check() -> UpdateCheck {
    UpdateCheck {
        api_base: "http://127.0.0.1:9".to_owned(),
        github_token: None,
        channel: DEV_CHANNEL.to_owned(),
        version: "4.0.0".to_owned(),
        commit: "abc1234".to_owned(),
    }
}

fn open_app_with(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
) -> (WindowHandle<Root>, Entity<AppView>) {
    open_app_configured(
        cx,
        config,
        startup,
        dev_update_check(),
        None,
        Environment::default(),
        None,
    )
}

fn open_app_with_askpass(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    askpass: Option<PathBuf>,
) -> (WindowHandle<Root>, Entity<AppView>) {
    open_app_configured(
        cx,
        config,
        startup,
        dev_update_check(),
        askpass,
        Environment::default(),
        None,
    )
}

fn open_app_checking(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    update_check: UpdateCheck,
) -> (WindowHandle<Root>, Entity<AppView>) {
    open_app_configured(
        cx,
        config,
        startup,
        update_check,
        None,
        Environment::default(),
        None,
    )
}

fn open_app_in(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    environment: Environment,
) -> (WindowHandle<Root>, Entity<AppView>) {
    open_app_configured(
        cx,
        config,
        startup,
        dev_update_check(),
        None,
        environment,
        None,
    )
}

/// Marks a test context whose GUI is initialised: `init` registers key bindings, so running it
/// again for a relaunched window would make one key press act twice.
struct GuiInitialised;

impl Global for GuiInitialised {}

/// A clock that the apps a test opens after installing it time replies by.
struct TestClock(Clock);

impl Global for TestClock {}

fn open_app_configured(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    update_check: UpdateCheck,
    askpass: Option<PathBuf>,
    environment: Environment,
    store: Option<Arc<dyn CredentialStore>>,
) -> (WindowHandle<Root>, Entity<AppView>) {
    cx.update(|cx| {
        if !cx.has_global::<GuiInitialised>() {
            init(cx).expect("GUI initialises");
            cx.set_global(GuiInitialised);
        }
    });
    // Opening a session reads the Sampling preset chip's choices on the GUI's tokio runtime,
    // and a read can finish before the test first waits for it. The test executor accepts that
    // wake only if parking was already allowed.
    cx.executor().allow_parking();
    let clock = cx.update(|cx| {
        cx.try_global::<TestClock>()
            .map_or_else(system_clock, |clock| clock.0.clone())
    });
    let inputs = ProcessInputs {
        environment,
        askpass,
        credential_store: store,
        clock,
    };
    let window = cx
        .update(|cx| open_main_window(cx, config, startup, update_check, inputs))
        .expect("main window opens");
    let view = window
        .read_with(cx, |root: &Root, _| {
            root.view()
                .clone()
                .downcast::<AppView>()
                .expect("root hosts the app view")
        })
        .expect("window is open");
    if view.read_with(cx, |view, _| matches!(view.screen(), Screen::Opening)) {
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        wait_until(&mut visual, |visual| is_idle(&view, visual));
    }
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
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());

    wait_until(&mut visual, |visual| {
        backend(&view, visual)
            == BackendState {
                model: ModelStatus::Ready(MOCK_MODEL.to_owned()),
                context_size: Some(MOCK_CONTEXT_SIZE),
            }
    });
}

#[gpui::test]
async fn a_backend_that_answers_the_model_request_with_not_found_is_reported_as_failed(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());

    wait_until(&mut visual, |visual| {
        matches!(backend(&view, visual).model, ModelStatus::Failed(_))
    });
    let state = backend(&view, &visual);
    let ModelStatus::Failed(reason) = &state.model else {
        panic!("the model probe did not fail: {state:?}");
    };
    assert!(reason.contains("404"), "{reason}");
    assert_eq!(state.context_size, None);
}

fn backend(view: &Entity<AppView>, visual: &VisualTestContext) -> BackendState {
    view.read_with(visual, |view, _| view.backend().clone())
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

/// GPUI's test platform shapes no text, so this builds its context on the text system the Linux
/// app draws with. It holds no system fonts, so only a bundled face can answer.
#[cfg(target_os = "linux")]
#[test]
fn text_at_weights_400_500_600_and_700_is_shaped_by_four_different_bundled_faces() {
    let platform_text = gpui_wgpu::CosmicTextSystem::new_without_system_fonts("Noto Sans");
    let mut cx = gpui::HeadlessAppContext::new(Arc::new(platform_text));
    cx.update(|cx| init(cx).expect("GUI initialises"));
    let text_system = gpui::WindowTextSystem::new(Arc::clone(cx.text_system()));

    let shaped = [
        gpui::FontWeight::NORMAL,
        gpui::FontWeight::MEDIUM,
        gpui::FontWeight::SEMIBOLD,
        gpui::FontWeight::BOLD,
    ]
    .map(|weight| {
        let text = gpui::SharedString::from("Medium and SemiBold differ");
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..gpui::font("Noto Sans")
            },
            ..Default::default()
        };
        let line = text_system.shape_line(text, px(16.), &[run], None);
        let [face] = line.runs.as_slice() else {
            panic!("one face shapes the line at {weight:?}: {:?}", line.runs);
        };
        (face.font_id, line.width)
    });

    let faces: std::collections::HashSet<_> = shaped.iter().map(|(face, _)| *face).collect();
    assert_eq!(faces.len(), shaped.len(), "{shaped:?}");
    // Each heavier face of Noto Sans is wider, so no weight was given another's face.
    assert!(
        shaped.windows(2).all(|pair| pair[0].1 < pair[1].1),
        "{shaped:?}"
    );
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

fn draw_again(visual: &mut VisualTestContext) {
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
}

fn rendered(visual: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    visual.debug_bounds(selector)
}

fn toast_count(visual: &mut VisualTestContext) -> usize {
    visual.update(|window, cx| window.notifications(cx).len())
}

fn capture_feedback(cx: &mut TestAppContext) -> Rc<RefCell<Vec<FeedbackText>>> {
    let shown = Rc::new(RefCell::new(Vec::new()));
    let captured = shown.clone();
    cx.update(|cx| observe_feedback_text(cx, move |text| captured.borrow_mut().push(text)));
    shown
}

fn assert_toast_text(shown: &RefCell<Vec<FeedbackText>>, text: &str) {
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Toast(text.to_owned().into()))
    );
}

fn assert_toast_mentions(shown: &RefCell<Vec<FeedbackText>>, fragments: &[&str]) {
    let shown = shown.borrow();
    let Some(FeedbackText::Toast(text)) = shown.last() else {
        panic!("expected a toast, observed {shown:?}");
    };
    for fragment in fragments {
        assert!(
            text.contains(fragment),
            "{fragment:?} is missing from {text:?}"
        );
    }
}

fn assert_report_text(shown: &RefCell<Vec<FeedbackText>>, title: &str, fragments: &[&str]) {
    let shown = shown.borrow();
    let Some(FeedbackText::Report {
        title: actual,
        body,
    }) = shown.last()
    else {
        panic!("expected the report {title:?}, observed {shown:?}");
    };
    assert_eq!(*actual, title);
    for fragment in fragments {
        assert!(
            body.contains(fragment),
            "{fragment:?} is missing from {body:?}"
        );
    }
}

fn advance_feedback_clock(visual: &VisualTestContext, duration: Duration) {
    visual.executor().advance_clock(duration);
    visual.run_until_parked();
}

#[gpui::test]
async fn the_sidebar_and_chat_fill_the_window_left_to_right(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_visual_app(cx, Config::default());

    let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    let window = visual.update(|window, _| window.viewport_size());

    assert!(sidebar.origin.x < chat.origin.x);
    assert_eq!(sidebar.size.width, px(260.));
    assert_eq!(chat.right(), window.width);
}

#[gpui::test]
async fn the_narrowest_window_keeps_the_chat_and_send_on_screen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_visual_app(cx, Config::default());

    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let window = visual.update(|window, _| window.viewport_size());
    let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    let send = rendered(&mut visual, SEND_SELECTOR).expect("Send renders");
    assert_eq!(chat.right(), window.width);
    assert!(
        chat.size.width >= px(320.),
        "the chat keeps its minimum width"
    );
    assert!(send.right() <= window.width, "Send is on screen");
    assert!(sidebar.size.width < px(260.));

    visual.simulate_resize(size(px(1000.), px(700.)));
    visual.run_until_parked();

    let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
    assert_eq!(sidebar.size.width, px(260.), "the saved width comes back");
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
    let chat_after = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    assert!(chat_after.size.width > chat_before.size.width);
    assert!(saved_config().window.sidebar_collapsed);

    visual.dispatch_action(ToggleSidebar);
    visual.run_until_parked();

    assert!(!view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    assert!(!saved_config().window.sidebar_collapsed);
}

#[gpui::test]
async fn the_sidebar_toggle_is_bound_to_a_key(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());

    cx.simulate_keystrokes(window.into(), TOGGLE_SIDEBAR_KEYS);
    assert!(view.read_with(cx, |view, _| view.sidebar_collapsed()));
}

#[gpui::test]
async fn a_saved_collapsed_sidebar_is_restored_on_launch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;

    let (_window, view, mut visual) = open_visual_app(cx, config);

    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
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

const PASSKEY: &str = "correct horse battery staple";
const WAIT_STEP: Duration = Duration::from_millis(5);
const WAIT_STEPS: u32 = 2000;

fn passkey(text: &str) -> zeroize::Zeroizing<String> {
    zeroize::Zeroizing::new(text.to_owned())
}

fn open_visual_app_with(
    cx: &mut TestAppContext,
    startup: Startup,
) -> (Entity<AppView>, VisualTestContext) {
    open_visual_app_with_config(cx, Config::default(), startup)
}

fn open_visual_app_with_config(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
) -> (Entity<AppView>, VisualTestContext) {
    let (window, view) = open_app_with(cx, config, startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    (view, visual)
}

/// Key derivation and database work run on the GUI's tokio runtime, so their completion is
/// awaited by polling with real sleeps while the test executor is allowed to park.
fn wait_until(
    visual: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    visual.executor().allow_parking();
    for _ in 0..WAIT_STEPS {
        visual.run_until_parked();
        if done(visual) {
            return;
        }
        std::thread::sleep(WAIT_STEP);
    }
    panic!("the view did not settle within {WAIT_STEPS} polls");
}

fn is_idle(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    !view.read_with(visual, |view, cx| view.is_busy(cx))
}

fn encrypted_dir_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    launch::acquire(&Target::explicit(&dir))
}

fn first_run_startup() -> Startup {
    launch::acquire(&Target::explicit(adamantine_config::data_dir()))
}

fn unlock_screen(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<adamantine_gui::screens::UnlockScreen> {
    view.read_with(visual, |view, _| match view.screen() {
        Screen::Unlock(screen) => screen.clone(),
        _ => panic!("the unlock screen is not showing"),
    })
}

fn first_run_screen(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<adamantine_gui::screens::FirstRunScreen> {
    view.read_with(visual, |view, _| match view.screen() {
        Screen::FirstRun(screen) => screen.clone(),
        _ => panic!("the first-run screen is not showing"),
    })
}

fn showing_layout(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| matches!(view.screen(), Screen::Main))
}

#[gpui::test]
async fn a_plaintext_directory_opens_straight_into_the_layout(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    assert!(showing_layout(&view, &visual));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert!(view.read_with(&visual, |view, _| view.keys().is_none()));
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_wrong_passkey_is_refused_inline_and_a_retry_unlocks(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, CHAT_SELECTOR), None);
    let screen = unlock_screen(&view, &visual);

    visual.simulate_input("not the passkey");
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert_eq!(
        screen.read_with(&visual, |screen, _| screen.error().map(str::to_owned)),
        Some(WRONG_PASSKEY_MESSAGE.to_owned())
    );
    assert!(rendered(&mut visual, UNLOCK_ERROR_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
    let focus = screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx));
    assert!(
        visual.update(|window, _| focus.is_focused(window)),
        "the passkey field keeps focus"
    );

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
}

/// Writes an executable `/bin/sh` askpass program that runs `body` into `dir`.
///
/// A child process does the writing. Were this process to hold a writable descriptor to the
/// script, a test forking on another thread would inherit it, and executing the script would
/// fail with "Text file busy" until that fork had run its own program.
#[cfg(unix)]
fn askpass_script(dir: &Path, body: &str) -> PathBuf {
    let program = dir.join("askpass");
    let output = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '#!/bin/sh\n%s\n' "$2" > "$1" && chmod 755 "$1""#,
            "sh",
        ])
        .arg(&program)
        .arg(body)
        .output()
        .expect("the script writer runs");
    assert!(
        output.status.success(),
        "askpass script is not written: {output:?}"
    );
    program
}

/// Opens an encrypted directory with an askpass program that runs the shell `body`.
#[cfg(unix)]
fn open_with_askpass_script(
    cx: &mut TestAppContext,
    body: &str,
) -> (Entity<AppView>, VisualTestContext, TempDir) {
    let tools = tempfile::tempdir().expect("askpass dir");
    let program = askpass_script(tools.path(), body);
    let (window, view) = open_app_with_askpass(
        cx,
        Config::default(),
        encrypted_dir_startup(),
        Some(program),
    );
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (view, visual, tools)
}

fn unlock_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    unlock_screen(view, visual).read_with(visual, |screen, _| screen.error().map(str::to_owned))
}

#[cfg(unix)]
#[gpui::test]
async fn a_passkey_from_askpass_unlocks_straight_into_the_layout(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _tools) = open_with_askpass_script(cx, &format!("echo '{PASSKEY}'"));

    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
}

#[cfg(unix)]
#[gpui::test]
async fn a_failing_askpass_falls_through_to_the_unlock_screen_with_the_reason(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _tools) =
        open_with_askpass_script(cx, "echo 'vault is locked' >&2\nexit 3");

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let note = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(note.starts_with("Askpass program failed: "), "{note}");
    assert!(note.contains("exit status: 3"), "{note}");
    assert!(note.contains("vault is locked"), "{note}");
    assert!(rendered(&mut visual, UNLOCK_ERROR_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
}

#[cfg(unix)]
#[gpui::test]
async fn an_askpass_that_prints_nothing_falls_through_with_the_reason(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _tools) = open_with_askpass_script(cx, "true");

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let note = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(note.starts_with("Askpass program failed: "), "{note}");
    assert!(note.contains("empty passkey"), "{note}");
}

#[cfg(unix)]
#[gpui::test]
async fn a_wrong_askpass_passkey_falls_through_and_says_so(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _tools) = open_with_askpass_script(cx, "echo not-the-passkey");

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert_eq!(
        unlock_error(&view, &visual),
        Some("Askpass passkey was wrong".to_owned())
    );
    assert!(!showing_layout(&view, &visual));
}

#[gpui::test]
async fn first_run_passkey_setup_creates_an_encrypted_directory_and_opens_the_layout(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, first_run_startup());
    assert!(rendered(&mut visual, FIRST_RUN_SELECTOR).is_some());
    let screen = first_run_screen(&view, &visual);

    visual.simulate_input(PASSKEY);
    let confirmation = screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx));
    visual.update(|window, cx| confirmation.focus(window, cx));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    let dir = adamantine_config::data_dir();
    assert!(dir.join(".salt").is_file());
    assert!(dir.join("data.db").is_file());
    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    drop(visual);
    drop(view);
    assert_eq!(
        adamantine_app::data_dir::classify(&dir).expect("directory is consistent"),
        DataDirState::Encrypted
    );
}

#[gpui::test]
async fn first_run_refuses_mismatched_passkeys(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, first_run_startup());
    let screen = first_run_screen(&view, &visual);

    visual.simulate_input(PASSKEY);
    let confirmation = screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx));
    visual.update(|window, cx| confirmation.focus(window, cx));
    visual.simulate_input("something else");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();

    assert!(rendered(&mut visual, FIRST_RUN_ERROR_SELECTOR).is_some());
    assert_eq!(
        screen.read_with(&visual, |screen, _| screen.error().map(str::to_owned)),
        Some("The passkeys do not match".to_owned())
    );
    assert!(!adamantine_config::data_dir().join(".salt").exists());
    assert!(!showing_layout(&view, &visual));
}

#[gpui::test]
async fn first_run_can_go_without_encryption(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, first_run_startup());
    let screen = first_run_screen(&view, &visual);

    screen.update(&mut visual, |_, cx| cx.emit(ScreenEvent::UsePlaintext));
    visual.run_until_parked();

    let dir = adamantine_config::data_dir();
    assert!(showing_layout(&view, &visual));
    assert!(dir.join("data.db").is_file());
    assert!(!dir.join(".salt").exists());
    assert!(view.read_with(&visual, |view, _| view.keys().is_none()));
}

#[gpui::test]
async fn the_open_view_holds_the_writer_lock(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, _visual) = open_visual_app_with(cx, plaintext_startup());
    let dir = adamantine_config::data_dir();

    assert!(matches!(
        WriterLock::acquire(&dir),
        Err(WriterLockError::Held { pid: Some(pid), .. }) if pid == std::process::id()
    ));
}

fn held_dir_startup(dir: &std::path::Path) -> (Startup, WriterLock) {
    let holder = WriterLock::acquire(dir).expect("the holder takes the lock");
    (launch::acquire(&Target::explicit(dir)), holder)
}

#[gpui::test]
async fn a_held_directory_shows_the_holder_and_a_retry_succeeds_once_released(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (startup, holder) = held_dir_startup(data_dir.path());
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert!(rendered(&mut visual, ERROR_SELECTOR).is_some());
    let screen = view.read_with(&visual, |view, _| match view.screen() {
        Screen::Error(screen) => screen.clone(),
        _ => panic!("the error screen is not showing"),
    });
    let (message, can_retry) = screen.read_with(&visual, |screen, _| {
        (screen.message().to_owned(), screen.can_retry())
    });
    assert!(
        message.contains(&format!("pid {}", std::process::id())),
        "{message}"
    );
    assert!(can_retry);
    screen.update(&mut visual, |_, cx| cx.emit(ScreenEvent::Retry));
    let next_screen = wait_for_retried_lock(&view, &mut visual, &screen);

    drop(holder);
    next_screen.update(&mut visual, |_, cx| cx.emit(ScreenEvent::Retry));
    wait_until(&mut visual, |visual| {
        first_run_screen_is_showing(&view, visual)
    });
}

fn wait_for_retried_lock(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    previous: &Entity<adamantine_gui::screens::ErrorScreen>,
) -> Entity<adamantine_gui::screens::ErrorScreen> {
    let mut next = None;
    wait_until(visual, |visual| {
        next = view.read_with(visual, |view, _| match view.screen() {
            Screen::Error(screen) if screen != previous => Some(screen.clone()),
            _ => None,
        });
        next.is_some()
    });
    next.expect("the retry showed a new error screen")
}

fn first_run_screen_is_showing(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| {
        matches!(view.screen(), Screen::FirstRun(_))
    })
}

#[gpui::test]
async fn a_view_without_the_lock_does_not_write_the_config(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _holder) = held_dir_startup(data_dir.path());
    let (window, _view) = open_app_with(cx, Config::default(), startup);

    cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    assert!(!adamantine_config::config_path().exists());
}

#[gpui::test]
async fn a_second_launch_focus_request_activates_the_window(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let startup = launch::acquire(&Target::explicit(data_dir.path()));
    let (window, _view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.deactivate_window();
    assert_eq!(visual.update(|_, cx| cx.active_window()), None);

    assert!(matches!(
        launch::acquire(&Target::explicit(data_dir.path())),
        Startup::FocusedRunningInstance
    ));
    wait_until(&mut visual, |visual| {
        visual.update(|_, cx| cx.active_window()) == Some(window.into())
    });
}

/// Every entry under `dir` with its contents, to prove a refused directory was not touched.
fn snapshot(
    dir: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    fn walk(
        dir: &std::path::Path,
        into: &mut std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>>,
    ) {
        for entry in std::fs::read_dir(dir).expect("directory is readable") {
            let path = entry.expect("entry is readable").path();
            if path.is_dir() {
                into.insert(path.clone(), None);
                walk(&path, into);
            } else {
                let bytes = std::fs::read(&path).expect("file is readable");
                into.insert(path, Some(bytes));
            }
        }
    }
    let mut entries = std::collections::BTreeMap::new();
    walk(dir, &mut entries);
    entries
}

fn error_message(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    view.read_with(visual, |view, cx| match view.screen() {
        Screen::Error(screen) => screen.read(cx).message().to_owned(),
        _ => panic!("the error screen is not showing"),
    })
}

fn launch_with_data_flag(dir: &std::path::Path) -> launch::Launch {
    let args = Args {
        data: Some(dir.to_path_buf()),
    };
    launch::prepare(&args, "stable", None)
        .expect("a foreign directory is refused on screen, not by error")
}

#[gpui::test]
async fn a_foreign_non_empty_data_directory_is_refused_and_left_untouched(cx: &mut TestAppContext) {
    let foreign = tempfile::tempdir().expect("temp dir");
    std::fs::write(foreign.path().join("notes.txt"), "not ours").expect("file is writable");
    std::fs::write(foreign.path().join("config.toml"), "this is = = not toml")
        .expect("file is writable");
    let before = snapshot(foreign.path());

    let launched = launch_with_data_flag(foreign.path());
    let (window, view) = open_app_with(cx, launched.config, launched.startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.simulate_resize(size(px(1000.), px(700.)));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();

    assert!(rendered(&mut visual, ERROR_SELECTOR).is_some());
    let message = error_message(&view, &visual);
    assert!(
        message.contains("does not appear to be an Adamantine Chat data directory"),
        "{message}"
    );
    assert!(view.read_with(&visual, |view, _| view.data_dir().is_none()));
    assert_eq!(snapshot(foreign.path()), before);
}

#[gpui::test]
async fn a_legacy_file_directory_is_refused_with_the_migration_instruction(
    cx: &mut TestAppContext,
) {
    let legacy = tempfile::tempdir().expect("temp dir");
    let sessions = legacy.path().join("sessions");
    std::fs::create_dir(&sessions).expect("dir is creatable");
    std::fs::write(sessions.join("one.json"), "{}").expect("file is writable");
    std::fs::write(legacy.path().join(".salt"), [7u8; 16]).expect("file is writable");

    let launched = launch_with_data_flag(legacy.path());
    let (window, view) = open_app_with(cx, launched.config, launched.startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();

    assert!(rendered(&mut visual, ERROR_SELECTOR).is_some());
    let message = error_message(&view, &visual);
    assert!(
        message.contains(&legacy.path().display().to_string()),
        "{message}"
    );
    assert!(message.contains("admc"), "{message}");
    assert!(!message.contains("remove"), "{message}");
    assert_eq!(
        std::fs::read(legacy.path().join(".salt")).expect("salt remains"),
        [7u8; 16]
    );
    assert!(!legacy.path().join("data.db").exists());
    assert!(sessions.join("one.json").exists());
}

#[gpui::test]
async fn an_abandoned_first_run_leaves_only_housekeeping_files_and_can_be_relaunched(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let launched = launch_with_data_flag(dir.path());
    let (window, view) = open_app_with(cx, launched.config, launched.startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(rendered(&mut visual, FIRST_RUN_SELECTOR).is_some());

    visual.simulate_resize(size(px(1000.), px(700.)));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(visual.simulate_close());
    window
        .update(&mut visual, |_, window, _| window.remove_window())
        .expect("window is open");
    visual.run_until_parked();
    drop(visual);
    drop(view);
    // A dropped entity is only released, and its writer lock with it, when the app flushes
    // effects, which an update does.
    cx.update(|_| ());

    let names: Vec<String> = std::fs::read_dir(dir.path())
        .expect("directory is readable")
        .map(|entry| {
            entry
                .expect("entry is readable")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    for name in &names {
        assert!(
            [".lock", ".lock.pid", ".gui.sock"].contains(&name.as_str()),
            "unexpected file {name} in {names:?}"
        );
    }
    let relaunched = launch_with_data_flag(dir.path());
    let Startup::Ready(opened) = relaunched.startup else {
        panic!("the relaunch was refused: {:?}", relaunched.startup);
    };
    assert_eq!(opened.directory.state(), DataDirState::FirstRun);
}

fn stored_sessions() -> Vec<SessionSummary> {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    sessions_store::list_sessions(&db, &DisplaySettings::new(&[], None)).expect("sessions list")
}

fn stored_name(id: &str) -> String {
    stored_sessions()
        .into_iter()
        .find(|summary| summary.id == id)
        .expect("the session is stored")
        .name
}

/// A plaintext start-up whose database already holds one session per entry of `seeds`, oldest
/// first, as `(name, message count)`. Returns the ids in the same order.
fn seeded_startup(seeds: &[(&str, usize)]) -> (Startup, Vec<String>) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let ids = seeds
        .iter()
        .map(|(name, messages)| {
            let mut session = adamantine_core::session::Session::default();
            let mut parent = None;
            for index in 0..*messages {
                let message = adamantine_core::session::Message::new(
                    adamantine_core::session::Role::User,
                    format!("message {index}"),
                );
                parent = Some(session.tree.push(parent, message));
            }
            let id = adamantine_core::session::generate_session_id();
            db.insert_session(&id, &session).expect("session is stored");
            sessions_store::rename_session(&db, &id, name).expect("session is renamed");
            id
        })
        .collect();
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), ids)
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"));
    visual.simulate_click(bounds.center(), Modifiers::none());
    settle_stored_work(visual);
}

fn click_row(visual: &mut VisualTestContext, id: &str) {
    click(visual, leak(row_selector(id)));
}

fn double_click_row(visual: &mut VisualTestContext, id: &str) {
    double_click(visual, leak(row_selector(id)));
}

fn double_click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = rendered(visual, selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"))
        .center();
    for click_count in [1, 2] {
        visual.simulate_event(MouseDownEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        visual.simulate_event(MouseUpEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    visual.run_until_parked();
}

fn open_id(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, _| view.open_session_id().map(str::to_owned))
}

fn listed_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .sessions()
            .iter()
            .map(|summary| summary.name.clone())
            .collect()
    })
}

fn chat_shows(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<(String, usize)> {
    view.read_with(visual, |view, cx| {
        view.chat()
            .read(cx)
            .shown()
            .map(|shown| (shown.name.clone(), shown.message_count))
    })
}

fn is_renaming(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).is_renaming())
}

fn begin_rename_by_double_click(view: &Entity<AppView>, visual: &mut VisualTestContext, id: &str) {
    double_click_row(visual, id);
    assert!(is_renaming(view, visual), "double-click starts a rename");
    assert!(rendered(visual, RENAME_INPUT_SELECTOR).is_some());
}

fn replace_edited_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input(text);
}

fn dialog_open(visual: &mut VisualTestContext) -> bool {
    visual.update(|window, cx| window.has_active_dialog(cx))
}

fn confirm_dialog(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
}

fn ask_to_delete(view: &Entity<AppView>, visual: &mut VisualTestContext, id: &str) {
    let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
    visual.update(|window, cx| {
        sidebar.update(cx, |sidebar, cx| sidebar.request_delete(id, window, cx));
    });
    visual.run_until_parked();
}

#[gpui::test]
async fn launch_opens_the_most_recent_session_when_none_was_remembered(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);

    let (view, visual) = open_visual_app_with(cx, startup);

    assert_eq!(listed_names(&view, &visual), ["Beta", "Alpha"]);
    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
    assert_eq!(chat_shows(&view, &visual), Some(("Beta".to_owned(), 0)));
}

#[gpui::test]
async fn an_empty_store_opens_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    assert_eq!(listed_names(&view, &visual), Vec::<String>::new());
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(chat_shows(&view, &visual), None);
    assert!(rendered(&mut visual, NEW_CHAT_SELECTOR).is_some());
}

#[gpui::test]
async fn selecting_a_row_opens_that_session_and_remembers_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click_row(&mut visual, &ids[0]);

    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(chat_shows(&view, &visual), Some(("Alpha".to_owned(), 2)));
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[0].as_str())
    );
}

#[gpui::test]
async fn a_character_session_row_shows_a_two_by_three_portrait(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir).unwrap().database;
    let png = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    let path = dir.join("ada.png");
    std::fs::write(&path, png).unwrap();
    let (slug, _) = adamantine_app::characters::import_character(&db, &path).unwrap();
    let id = sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &slug,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
        &adamantine_core::preset::ContextPreset::default(),
    )
    .unwrap();
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    let row = rendered(&mut visual, leak(row_selector(&id))).unwrap();
    let portrait = rendered(&mut visual, leak(portrait_selector(&id)))
        .expect("a character portrait is rendered");
    assert!(row.contains(&portrait.origin));
    assert!(row.contains(&portrait.bottom_right()));
    assert_eq!(portrait.size.width * 1.5, portrait.size.height);
    let source = Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        png.to_vec(),
    ));
    assert!(view.read_with(&visual, |_, cx| source.is_asset_cached(cx)));

    // Setting the picture re-encodes the imported PNG without the card metadata.
    let replacement = view.read_with(&visual, |view, _| {
        let db = view.database().unwrap();
        adamantine_app::characters::set_character_picture(db, &slug, png).unwrap();
        db.load_character_picture(&slug).unwrap().unwrap()
    });
    assert_ne!(replacement, png);
    let new_source = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, replacement));
    assert!(!view.read_with(&visual, |_, cx| new_source.is_asset_cached(cx)));
    click_row(&mut visual, &id);
    assert!(view.read_with(&visual, |_, cx| new_source.is_asset_cached(cx)));
}

#[gpui::test]
async fn slash_clear_creates_opens_and_stores_a_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);

    let stored = stored_sessions();
    assert_eq!(stored.len(), 2);
    let created = stored
        .iter()
        .find(|summary| summary.id != ids[0])
        .expect("a new session is stored");
    assert_eq!(listed_names(&view, &visual).len(), 2);
    assert_eq!(open_id(&view, &visual), Some(created.id.clone()));
    assert_eq!(chat_shows(&view, &visual), Some((created.name.clone(), 0)));
    assert!(rendered(&mut visual, leak(row_selector(&created.id))).is_some());
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(created.id.as_str())
    );
}

fn wizard_is_offered(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.new_chat_wizard().is_some())
}

fn bounds_of(visual: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"))
}

#[gpui::test]
async fn the_sidebar_is_laid_out_header_search_rows_and_footer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    let sidebar = bounds_of(&mut visual, SIDEBAR_SELECTOR);
    let collapse = bounds_of(&mut visual, COLLAPSE_SIDEBAR_SELECTOR);
    let wordmark = bounds_of(&mut visual, WORDMARK_SELECTOR);
    let search = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
    let library_button = bounds_of(&mut visual, LIBRARY_BUTTON_SELECTOR);
    let new_chat = bounds_of(&mut visual, NEW_CHAT_SELECTOR);
    let row = bounds_of(&mut visual, leak(row_selector(&ids[0])));
    let gear = bounds_of(&mut visual, SETTINGS_BUTTON_SELECTOR);

    assert_eq!(sidebar.size.width, px(260.));
    for button in [collapse, library_button, new_chat, gear] {
        assert_eq!(button.size, size(px(32.), px(32.)));
    }
    assert_eq!(collapse.left() - sidebar.left(), px(16.));
    assert_eq!(collapse.top() - sidebar.top(), px(16.));
    assert_eq!(wordmark.left() - collapse.right(), px(8.));
    assert_eq!(search.top() - collapse.bottom(), px(8.));
    assert_eq!(search.size.height, px(32.));
    assert_eq!(library_button.left() - search.right(), px(6.));
    assert_eq!(new_chat.left() - library_button.right(), px(6.));
    assert_eq!(library_button.top(), search.top());
    assert_eq!(new_chat.top(), search.top());
    assert_eq!(sidebar.right() - new_chat.right(), px(16.));
    assert_eq!(row.top() - search.bottom(), px(8.));
    assert!(row.bottom() <= gear.top());
    assert_eq!(sidebar.bottom() - gear.bottom(), px(16.));
}

#[gpui::test]
async fn the_header_controls_fit_in_the_narrowest_sidebar(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_width = 1.;
    let (_view, mut visual) = open_visual_app_with_config(cx, config, plaintext_startup());

    let sidebar = bounds_of(&mut visual, SIDEBAR_SELECTOR);
    assert!(bounds_of(&mut visual, NEW_CHAT_SELECTOR).right() <= sidebar.right());
    let search = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
    assert!(search.size.width >= px(90.), "{search:?}");
}

#[gpui::test]
async fn a_row_shows_its_portrait_title_last_message_and_age(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    let row = bounds_of(&mut visual, leak(row_selector(&ids[0])));
    let portrait = bounds_of(&mut visual, leak(portrait_selector(&ids[0])));
    let title = bounds_of(&mut visual, leak(title_selector(&ids[0])));
    let age = bounds_of(&mut visual, leak(age_selector(&ids[0])));
    let preview = bounds_of(&mut visual, leak(preview_selector(&ids[0])));
    let previous_row = bounds_of(&mut visual, leak(row_selector(&ids[1])));
    for part in [portrait, title, age, preview] {
        assert!(row.contains(&part.origin) && row.contains(&part.bottom_right()));
    }
    assert_eq!(row.top() - previous_row.bottom(), px(2.));
    assert_eq!(portrait.size, size(px(32.), px(48.)));
    assert_eq!(portrait.left() - row.left(), px(8.));
    assert_eq!(portrait.top() - row.top(), px(8.));
    assert_eq!(row.bottom() - portrait.bottom(), px(8.));
    assert_eq!(title.left() - portrait.right(), px(10.));
    assert_eq!(preview.top() - title.bottom(), px(1.));
    assert_eq!(preview.top(), age.top());
    assert_eq!(age.left() - preview.right(), px(6.));
    assert_eq!(row.right() - age.right(), px(8.));
    assert_eq!(rendered(&mut visual, leak(preview_selector(&ids[1]))), None);
    assert!(rendered(&mut visual, leak(portrait_selector(&ids[1]))).is_some());
    let age_alone = bounds_of(&mut visual, leak(age_selector(&ids[1])));
    assert_eq!(previous_row.right() - age_alone.right(), px(8.));
    let shown = view.read_with(&visual, |view, cx| {
        let rows = view.sidebar().read(cx).sessions();
        rows.iter()
            .map(|row| (row.preview.clone(), row.age_label()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        shown,
        [
            (None, "now".to_owned()),
            (Some("You: message 1".to_owned()), "now".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_row_without_a_character_shows_a_monogram_of_its_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let muted = visual.update(|_, cx| Theme::global(cx).muted);

    let portrait = bounds_of(&mut visual, leak(portrait_selector(&ids[0])));
    assert_eq!(portrait.size.width * 1.5, portrait.size.height);
    let tile = visual.update(|window, _| {
        let area = portrait.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == area)
            .map(|quad| quad.background)
    });
    let tile = tile.expect("the portrait paints a tile of its own");
    assert_ne!(tile, Background::from(muted), "not the grey user-icon tile");
}

#[gpui::test]
async fn a_rows_preview_follows_the_reply_that_arrives(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    send_message(&view, &mut visual, "Hello");

    let preview = view.read_with(&visual, |view, cx| {
        view.sidebar().read(cx).sessions()[0].preview.clone()
    });
    assert_eq!(preview.as_deref(), Some("Assistant: ok"));
}

#[gpui::test]
async fn the_collapse_button_hides_the_sidebar_and_another_brings_it_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    assert_eq!(rendered(&mut visual, EXPAND_SIDEBAR_SELECTOR), None);
    let collapse = bounds_of(&mut visual, COLLAPSE_SIDEBAR_SELECTOR);

    click(&mut visual, COLLAPSE_SIDEBAR_SELECTOR);

    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert!(saved_config().window.sidebar_collapsed);
    let expand = bounds_of(&mut visual, EXPAND_SIDEBAR_SELECTOR);
    assert_eq!(
        expand.size, collapse.size,
        "both buttons are the same icon button"
    );
    assert!(expand.right() <= bounds_of(&mut visual, CHAT_SELECTOR).left());

    activate_focused(&mut visual);
    visual.run_until_parked();

    assert!(
        !view.read_with(&visual, |view, _| view.sidebar_collapsed()),
        "the button that brings the sidebar back has the focus once it is collapsed"
    );
    assert_eq!(rendered(&mut visual, EXPAND_SIDEBAR_SELECTOR), None);
    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(
        view.read_with(&visual, |view, _| view.sidebar_collapsed()),
        "and the collapse button has it once the sidebar is back"
    );
}

#[gpui::test]
async fn the_library_button_opens_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    allow_library_reads(&visual);
    click(&mut visual, LIBRARY_BUTTON_SELECTOR);

    assert!(view.read_with(&visual, |view, _| view.library().is_some()));
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
}

#[gpui::test]
async fn the_new_chat_button_opens_the_wizard_and_stores_nothing_yet(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(rendered(&mut visual, EMPTY_NEW_CHAT_SELECTOR), None);

    allow_library_reads(&visual);
    click(&mut visual, NEW_CHAT_SELECTOR);

    assert!(wizard_is_offered(&view, &visual));
    assert!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR).is_some());
    assert_eq!(stored_sessions().len(), 1);
}

#[gpui::test]
async fn with_no_sessions_the_list_offers_one_new_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let offered = bounds_of(&mut visual, EMPTY_NEW_CHAT_SELECTOR);
    assert!(offered.top() >= bounds_of(&mut visual, SEARCH_FIELD_SELECTOR).bottom());
    assert!(offered.bottom() <= bounds_of(&mut visual, SETTINGS_BUTTON_SELECTOR).top());

    allow_library_reads(&visual);
    click(&mut visual, EMPTY_NEW_CHAT_SELECTOR);

    assert!(wizard_is_offered(&view, &visual));
}

#[gpui::test]
async fn a_chat_made_from_the_empty_list_leaves_the_keyboard_working(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    allow_library_reads(&visual);
    // From the sidebar, Tab passes the collapse button, the search field and its two buttons.
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "tab tab tab tab tab");
    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(
        wizard_is_offered(&view, &visual),
        "the fifth stop is the list's New session"
    );
    wait_until(&mut visual, |visual| {
        wizard_value(&view, visual, |wizard| !wizard.card_labels().is_empty())
    });
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    for _ in 0..3 {
        keys(&mut visual, primary_enter());
    }
    assert!(!wizard_is_offered(&view, &visual));
    assert_eq!(rendered(&mut visual, EMPTY_NEW_CHAT_SELECTOR), None);
    keys(&mut visual, TOGGLE_SIDEBAR_KEYS);

    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
}

fn shown_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .shown_sessions()
            .map(|summary| summary.name.clone())
            .collect()
    })
}

fn chats_heading(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).chats_heading())
}

fn search_chats(visual: &mut VisualTestContext, query: &str) {
    click(visual, SEARCH_FIELD_SELECTOR);
    keys(visual, "ctrl-a backspace");
    visual.simulate_input(query);
    visual.run_until_parked();
}

fn sidebar_has_focus(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
    visual.update(|window, cx| sidebar.read(cx).focus_handle(cx).is_focused(window))
}

#[gpui::test]
async fn the_search_field_filters_rows_by_name_under_the_chats_heading(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Dragon plans", 1), ("Castle", 1), ("A dragonfly", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(rendered(&mut visual, CHATS_HEADING_SELECTOR), None);
    let open = open_id(&view, &visual);

    search_chats(&mut visual, "DRAGON");

    assert_eq!(shown_names(&view, &visual), ["A dragonfly", "Dragon plans"]);
    assert_eq!(
        chats_heading(&view, &visual).as_deref(),
        Some("Sessions (2)")
    );
    let heading = bounds_of(&mut visual, CHATS_HEADING_SELECTOR);
    assert!(heading.top() >= bounds_of(&mut visual, SEARCH_FIELD_SELECTOR).bottom());
    assert!(heading.bottom() <= bounds_of(&mut visual, leak(row_selector(&ids[2]))).top());
    assert_eq!(rendered(&mut visual, leak(row_selector(&ids[1]))), None);
    assert!(rendered(&mut visual, leak(row_selector(&ids[0]))).is_some());
    assert_eq!(open_id(&view, &visual), open, "filtering opens nothing");
    assert_eq!(listed_names(&view, &visual).len(), 3);

    // Every row's last message says "message 0", which is not its name.
    search_chats(&mut visual, "message");

    assert_eq!(shown_names(&view, &visual), Vec::<String>::new());
    assert_eq!(
        chats_heading(&view, &visual).as_deref(),
        Some("Sessions (0)")
    );
    assert!(rendered(&mut visual, CHATS_HEADING_SELECTOR).is_some());
    assert_eq!(
        rendered(&mut visual, EMPTY_NEW_CHAT_SELECTOR),
        None,
        "a filter that matches nothing is not an empty list of sessions"
    );

    search_chats(&mut visual, "");

    assert_eq!(rendered(&mut visual, CHATS_HEADING_SELECTOR), None);
}

#[gpui::test]
async fn the_arrows_move_only_over_the_rows_the_filter_shows(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Keep one", 0), ("Hidden", 0), ("Keep two", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search_chats(&mut visual, "keep");

    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down down");
    activate_focused(&mut visual);
    visual.run_until_parked();

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
}

/// Counts the presses of Down that no list moved its cursor for, which go on to the app.
fn count_downs_handed_on(visual: &mut VisualTestContext) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0));
    let counted = count.clone();
    visual.update(|_, cx| {
        cx.on_action(move |_: &NextItem, _| counted.set(counted.get() + 1));
    });
    count
}

#[gpui::test]
async fn down_on_the_last_session_hands_the_key_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("First", 0), ("Second", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    let handed_on = count_downs_handed_on(&mut visual);

    keys(&mut visual, "down down");
    assert_eq!(handed_on.get(), 0, "the cursor moved for both");
    keys(&mut visual, "down");

    assert_eq!(handed_on.get(), 1);
}

#[gpui::test]
async fn down_on_the_last_message_hands_the_key_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    keys(&mut visual, PANE_FOCUS_KEYS[1]);
    let handed_on = count_downs_handed_on(&mut visual);

    keys(&mut visual, "down down");
    assert_eq!(handed_on.get(), 0, "the cursor moved for both");
    keys(&mut visual, "down");

    assert_eq!(handed_on.get(), 1);
    assert_eq!(
        rows_showing_actions(&mut visual, 2),
        [1],
        "the last message keeps the focus"
    );
}

#[gpui::test]
async fn a_row_the_filter_hides_after_a_rename_leaves_the_keyboard_in_the_sidebar(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Keep me", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search_chats(&mut visual, "keep");
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down f2 ctrl-a");
    visual.simulate_input("Gone");

    press_enter(&mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(listed_names(&view, &visual), ["Gone"]);
    assert_eq!(shown_names(&view, &visual), Vec::<String>::new());
    assert!(!is_renaming(&view, &visual));
    assert!(sidebar_has_focus(&view, &mut visual));
}

#[gpui::test]
async fn filtering_out_the_row_being_renamed_ends_the_rename(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    begin_rename_by_double_click(&view, &mut visual, &ids[0]);

    search_chats(&mut visual, "beta");

    assert!(!is_renaming(&view, &visual));
    search_chats(&mut visual, "");
    assert_eq!(rendered(&mut visual, RENAME_INPUT_SELECTOR), None);
}

#[gpui::test]
async fn ctrl_f_focuses_the_sidebar_search_from_anywhere_in_the_main_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for (index, pane) in PANE_FOCUS_KEYS.into_iter().enumerate() {
        keys(&mut visual, pane);

        keys(&mut visual, filter_shortcut());
        visual.simulate_input("alp");
        visual.run_until_parked();

        assert_eq!(shown_names(&view, &visual), ["Alpha"], "from pane {index}");
        keys(&mut visual, "ctrl-a backspace");
    }
}

#[gpui::test]
async fn ctrl_f_brings_a_collapsed_sidebar_back_to_search_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    keys(&mut visual, filter_shortcut());
    visual.simulate_input("alp");
    visual.run_until_parked();

    assert!(!view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert_eq!(shown_names(&view, &visual), ["Alpha"]);
}

#[gpui::test]
async fn ctrl_f_does_nothing_while_a_dialog_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    ask_to_delete(&view, &mut visual, &ids[0]);

    keys(&mut visual, filter_shortcut());
    visual.simulate_input("alp");
    visual.run_until_parked();

    assert!(dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert_eq!(shown_names(&view, &visual), ["Beta", "Alpha"]);
}

#[gpui::test]
async fn double_clicking_a_row_renames_it_inline_on_enter(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);
    replace_edited_text(&mut visual, "  Dragon plans ");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();

    assert!(!is_renaming(&view, &visual));
    assert_eq!(rendered(&mut visual, RENAME_INPUT_SELECTOR), None);
    assert_eq!(listed_names(&view, &visual), ["Beta", "Dragon plans"]);
    let stored: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(stored, ["Beta", "Dragon plans"]);
    assert_eq!(
        chat_shows(&view, &visual),
        Some(("Dragon plans".to_owned(), 1))
    );
}

#[gpui::test]
async fn escape_cancels_an_inline_rename(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);
    replace_edited_text(&mut visual, "Never saved");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!is_renaming(&view, &visual));
    assert_eq!(listed_names(&view, &visual), ["Alpha"]);
    assert_eq!(stored_sessions()[0].name, "Alpha");
}

#[gpui::test]
async fn an_empty_name_is_refused_and_the_rename_stays_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);
    replace_edited_text(&mut visual, "   ");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();

    assert!(is_renaming(&view, &visual));
    let error = view.read_with(&visual, |view, cx| {
        view.sidebar().read(cx).error().map(str::to_owned)
    });
    assert!(error.is_some_and(|message| message.contains("empty")));
    assert_eq!(stored_sessions()[0].name, "Alpha");
}

fn menu_session(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).menu_session(cx).map(str::to_owned)
    })
}

/// Opens "First", "Second" and "Third", of which the last is listed first and open, and puts
/// the focus on the second row listed.
fn open_with_a_focused_row(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, Vec<String>) {
    let (startup, ids) = seeded_startup(&[("First", 0), ("Second", 0), ("Third", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    activate_window(&mut visual);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down down");
    (view, visual, ids)
}

#[gpui::test]
async fn the_new_item_key_in_the_session_list_opens_the_new_chat_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _ids) = open_with_a_focused_row(cx);
    allow_library_reads(&visual);

    keys(&mut visual, NEW_ITEM_KEYS);

    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
    assert_eq!(stored_sessions().len(), 3, "nothing is stored yet");
}

#[gpui::test]
async fn the_new_item_key_in_an_empty_session_list_opens_the_new_chat_wizard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    allow_library_reads(&visual);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);

    keys(&mut visual, NEW_ITEM_KEYS);

    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
}

#[gpui::test]
async fn shift_f10_and_the_menu_key_open_the_focused_rows_menu_at_the_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);
    let open = open_id(&view, &visual);

    for opener in ["shift-f10", "menu"] {
        keys(&mut visual, opener);

        assert_eq!(
            menu_session(&view, &visual).as_ref(),
            Some(&ids[1]),
            "{opener}"
        );
        let row = bounds_of(&mut visual, leak(row_selector(&ids[1])));
        let menu = bounds_of(&mut visual, ROW_MENU_SELECTOR);
        assert!(
            (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
            "menu {menu:?}, row {row:?}"
        );

        keys(&mut visual, "escape");
        assert!(!menu_is_open(&mut visual));
        assert_eq!(menu_session(&view, &visual), None);
    }

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);

    assert!(is_renaming(&view, &visual), "the first entry is Rename");
    keys(&mut visual, "ctrl-a");
    visual.simulate_input("Renamed");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(listed_names(&view, &visual), ["Third", "Renamed", "First"]);
    assert_eq!(open_id(&view, &visual), open, "the menu opens no session");
}

#[gpui::test]
async fn delete_chosen_from_the_menu_asks_and_cancelling_returns_to_the_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);

    assert!(dialog_open(&mut visual), "the second entry is Delete");
    assert!(!menu_is_open(&mut visual));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    assert_eq!(stored_sessions().len(), 3);
    keys(&mut visual, "f2");
    assert!(is_renaming(&view, &visual), "the row has the focus again");
    keys(&mut visual, "ctrl-a");
    visual.simulate_input("Still second");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(stored_name(&ids[1]), "Still second");
}

#[gpui::test]
async fn right_click_opens_that_rows_menu_at_the_pointer_and_its_entries_click(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);
    let open = open_id(&view, &visual);
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    let position = bounds_of(&mut visual, leak(row_selector(&ids[0]))).center();

    right_click_at(&mut visual, position);

    assert_eq!(menu_session(&view, &visual).as_ref(), Some(&ids[0]));
    assert_eq!(
        open_id(&view, &visual),
        open,
        "right-click opens no session"
    );
    let menu = bounds_of(&mut visual, ROW_MENU_SELECTOR);
    assert!(
        (menu.top() - position.y).abs() < px(2.) && (menu.left() - position.x).abs() < px(2.),
        "menu {menu:?}, pointer {position:?}"
    );

    visual.simulate_click(
        point(menu.center().x, menu.top() + menu.size.height / 4.),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert!(!menu_is_open(&mut visual));
    assert!(is_renaming(&view, &visual), "clicking Rename renames");
    keys(&mut visual, "ctrl-a");
    visual.simulate_input("Clicked");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(stored_name(&ids[0]), "Clicked");
}

#[gpui::test]
async fn a_row_menu_closes_when_the_focus_leaves_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_with_a_focused_row(cx);
    keys(&mut visual, "shift-f10");
    assert!(menu_is_open(&mut visual));

    keys(&mut visual, PANE_FOCUS_KEYS[2]);

    assert!(!menu_is_open(&mut visual));
    assert_eq!(menu_session(&view, &visual), None);
}

#[gpui::test]
async fn a_row_menu_closes_when_its_row_goes_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);
    keys(&mut visual, "shift-f10");
    let sidebar = view.read_with(&visual, |view, _| view.sidebar().clone());

    sidebar.update(&mut visual, |sidebar, cx| {
        let remaining = sidebar
            .sessions()
            .iter()
            .filter(|session| session.id != ids[1])
            .cloned()
            .collect();
        sidebar.show(remaining, None, Default::default(), cx);
    });
    visual.run_until_parked();

    assert!(!menu_is_open(&mut visual));
    assert!(sidebar_has_focus(&view, &mut visual));
}

#[gpui::test]
async fn the_menu_keys_leave_the_rename_field_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_with_a_focused_row(cx);
    keys(&mut visual, "f2");

    for opener in ["shift-f10", "menu"] {
        keys(&mut visual, opener);

        assert!(!menu_is_open(&mut visual), "{opener}");
        assert!(is_renaming(&view, &visual));
    }
}

fn delete_question(name: &str) -> FeedbackText {
    FeedbackText::Question {
        title: "Delete session",
        body: format!(
            "Delete the session \"{name}\"? Its messages are removed for good. This cannot be \
             undone."
        )
        .into(),
    }
}

#[gpui::test]
async fn delete_asks_first_and_cancelling_keeps_the_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    ask_to_delete(&view, &mut visual, &ids[0]);

    assert!(dialog_open(&mut visual));
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(shown.borrow().last(), Some(&delete_question("Alpha")));
    assert_eq!(
        stored_sessions().len(),
        2,
        "nothing is deleted before confirming"
    );

    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert_eq!(stored_sessions().len(), 2);
    assert_eq!(listed_names(&view, &visual), ["Beta", "Alpha"]);
}

#[gpui::test]
async fn a_delete_asked_by_key_starts_on_cancel_and_enter_does_not_confirm_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, ids) = open_with_a_focused_row(cx);

    keys(&mut visual, "delete");
    assert_eq!(shown.borrow().last(), Some(&delete_question("Second")));

    activate_focused(&mut visual);
    visual.run_until_parked();

    assert!(!dialog_open(&mut visual), "Enter pressed Cancel");
    assert_eq!(stored_sessions().len(), 3);

    keys(&mut visual, "delete");
    assert!(dialog_open(&mut visual), "the row has the focus again");
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    visual.run_until_parked();

    assert!(!dialog_open(&mut visual));
    assert_eq!(listed_names(&view, &visual), ["Third", "First"]);
    assert!(stored_sessions().iter().all(|summary| summary.id != ids[1]));
    assert!(
        sidebar_has_focus(&view, &mut visual),
        "the focus cannot return to a row that is gone"
    );
}

#[gpui::test]
async fn delete_session_confirmed_from_the_menu_removes_that_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_with_a_focused_row(cx);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(listed_names(&view, &visual), ["Third", "First"]);
    assert_eq!(stored_sessions().len(), 2);
    assert!(sidebar_has_focus(&view, &mut visual));
}

#[gpui::test]
async fn confirming_a_delete_removes_the_session_and_opens_the_next(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));

    ask_to_delete(&view, &mut visual, &ids[1]);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(!dialog_open(&mut visual));
    assert_eq!(listed_names(&view, &visual), ["Alpha"]);
    let stored: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(stored, ["Alpha"]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[0].as_str())
    );

    ask_to_delete(&view, &mut visual, &ids[0]);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_sessions(), Vec::new());
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(chat_shows(&view, &visual), None);
    assert_eq!(saved_config().window.last_session, None);
}

/// Opening one session and then another before the first has been read shows the second, even
/// though the first reading, of a long session, finishes last: it is dropped.
#[gpui::test]
async fn a_session_opened_after_another_stays_open_when_the_first_reading_finishes_last(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 3000), ("Beta", 0), ("Gamma", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual), Some(ids[2].clone()));

    for id in [&ids[0], &ids[1]] {
        let row = rendered(&mut visual, leak(row_selector(id))).expect("the row renders");
        visual.simulate_click(row.center(), Modifiers::none());
    }
    settle_stored_work(&mut visual);
    // A reading of Alpha that was not dropped would still be running on the runtime.
    std::thread::sleep(Duration::from_secs(3));
    visual.run_until_parked();

    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
    assert_eq!(
        chat_shows(&view, &visual).map(|(name, _)| name),
        Some("Beta".to_owned())
    );
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[1].as_str())
    );
}

/// Closes the window and drops the view, which releases the data directory's writer lock.
fn close_app(
    window: WindowHandle<Root>,
    view: Entity<AppView>,
    mut visual: VisualTestContext,
    cx: &mut TestAppContext,
) {
    window
        .update(&mut visual, |_, window, _| window.remove_window())
        .expect("window is open");
    visual.run_until_parked();
    drop(visual);
    drop(view);
    cx.update(|_| ());
}

fn relaunch(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let dir = adamantine_config::data_dir();
    let startup = launch::acquire(&Target::explicit(&dir));
    open_visual_app_with_config(cx, saved_config(), startup)
}

#[gpui::test]
async fn the_last_open_session_is_reopened_after_a_restart(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 3), ("Beta", 0)]);
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    click_row(&mut visual, &ids[0]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    close_app(window, view, visual, cx);

    let (view, visual) = relaunch(cx);

    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(chat_shows(&view, &visual), Some(("Alpha".to_owned(), 3)));
}

#[gpui::test]
async fn a_remembered_session_that_cannot_open_stays_in_the_config(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Beta", 0)]);
    std::fs::write(
        adamantine_config::config_path(),
        format!("[window]\nlast_session = \"{}\"\n", ids[0]),
    )
    .unwrap();
    rusqlite::Connection::open(data_dir.path().join("data.db"))
        .unwrap()
        .execute("UPDATE sessions SET model = x'00' WHERE id = ?1", [&ids[0]])
        .unwrap();

    let (view, visual) = open_visual_app_with_config(cx, saved_config(), startup);

    assert_eq!(listed_names(&view, &visual), ["Beta", "Alpha"]);
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[0].as_str())
    );
}

#[gpui::test]
async fn a_remembered_session_that_is_gone_falls_back_to_the_most_recent(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    click_row(&mut visual, &ids[0]);
    close_app(window, view, visual, cx);
    {
        let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database opens");
        sessions_store::delete_session(&db, &ids[0]).expect("session is deleted");
    }

    let (view, visual) = relaunch(cx);

    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
}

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

const BEARER_TOKEN: &str = "s3cret";

fn mock_backend_url(server: &MockServer) -> String {
    format!("{}/v1", server.uri())
}

fn mock_models(runtime: &Runtime, server: &MockServer, response: ResponseTemplate) {
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(response)
            .mount(server),
    );
}

// ---------------------------------------------------------------------------------------------
// Streaming chat
// ---------------------------------------------------------------------------------------------

const CHAT_NAME: &str = "Chat";

fn sse_line(token: &str) -> String {
    format!("data: {}\n\n", json!({ "choices": [{ "text": token }] }))
}

fn sse_body(tokens: &[&str]) -> String {
    let mut body: String = tokens.iter().map(|token| sse_line(token)).collect();
    body.push_str("data: [DONE]\n\n");
    body
}

/// A streamed completion served over a raw socket, because the mock server answers a request in
/// one piece. Each phase of the body is written when the test calls [`ScriptedStream::release`]
/// (the first as soon as the request arrives), so a test can look at the view between parts.
struct ScriptedStream {
    api_url: String,
    next_phase: Arc<Notify>,
    client_left: Arc<AtomicBool>,
    following_prompt: Arc<std::sync::Mutex<Option<String>>>,
}

impl ScriptedStream {
    fn start(runtime: &Runtime, phases: Vec<Vec<String>>) -> Self {
        let next_phase = Arc::new(Notify::new());
        let client_left = Arc::new(AtomicBool::new(false));
        let following_prompt = Arc::new(std::sync::Mutex::new(None));
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        runtime.spawn(Self::serve(
            listener,
            phases,
            next_phase.clone(),
            client_left.clone(),
            following_prompt.clone(),
        ));
        Self {
            api_url,
            next_phase,
            client_left,
            following_prompt,
        }
    }

    /// The connection that asks for a completion. Anything else, such as the app's probes, is
    /// told there is no such endpoint.
    async fn accept_completion(listener: &TcpListener) -> (tokio::net::TcpStream, Vec<u8>) {
        loop {
            let (mut socket, _) = listener.accept().await.expect("client connects");
            let mut buffer = [0u8; 4096];
            let mut request = Vec::new();
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.expect("request is read");
                assert!(read > 0, "a request ended before its head did");
                request.extend_from_slice(&buffer[..read]);
            }
            if request.starts_with(b"POST /v1/completions ") {
                return (socket, request);
            }
            socket
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await
                .expect("the refusal is written");
        }
    }

    async fn serve(
        listener: TcpListener,
        phases: Vec<Vec<String>>,
        next_phase: Arc<Notify>,
        client_left: Arc<AtomicBool>,
        following_prompt: Arc<std::sync::Mutex<Option<String>>>,
    ) {
        let (mut socket, _) = Self::accept_completion(&listener).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        socket
            .write_all(head.as_bytes())
            .await
            .expect("head is written");
        let (mut reader, mut writer) = socket.into_split();
        let disconnected = async move {
            let mut buffer = [0u8; 64];
            while reader.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
        };
        let writing = async {
            for (index, phase) in phases.iter().enumerate() {
                if index > 0 {
                    next_phase.notified().await;
                }
                for token in phase {
                    let chunk = sse_line(token);
                    let framed = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                    writer
                        .write_all(framed.as_bytes())
                        .await
                        .expect("chunk is written");
                }
            }
            next_phase.notified().await;
            let done = "data: [DONE]\n\n";
            let framed = format!("{:x}\r\n{done}\r\n0\r\n\r\n", done.len());
            writer
                .write_all(framed.as_bytes())
                .await
                .expect("end is written");
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = disconnected => client_left.store(true, Ordering::SeqCst),
            () = writing => {}
        }
        // The request that takes over from a stopped one is recorded and left unanswered.
        let (mut socket, mut request) = Self::accept_completion(&listener).await;
        let prompt = Self::read_prompt(&mut socket, &mut request).await;
        *following_prompt.lock().expect("the prompt is not poisoned") = Some(prompt);
        std::future::pending::<()>().await;
    }

    /// Reads the rest of `request`, whose head is complete, and returns the prompt in its body.
    async fn read_prompt(socket: &mut tokio::net::TcpStream, request: &mut Vec<u8>) -> String {
        loop {
            let head = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .expect("the head is complete");
            if let Ok(body) = serde_json::from_slice::<serde_json::Value>(&request[head + 4..]) {
                return body["prompt"]
                    .as_str()
                    .expect("the prompt is text")
                    .to_owned();
            }
            let mut buffer = [0u8; 4096];
            let read = socket.read(&mut buffer).await.expect("the body is read");
            assert!(read > 0, "a request ended before its body did");
            request.extend_from_slice(&buffer[..read]);
        }
    }

    /// The prompt of the request that followed the one the client left, once it has arrived.
    fn following_prompt(&self) -> Option<String> {
        self.following_prompt
            .lock()
            .expect("the prompt is not poisoned")
            .clone()
    }

    /// Lets the server write its next phase, or end the body once every phase is written.
    fn release(&self) {
        self.next_phase.notify_one();
    }

    fn client_left(&self) -> bool {
        self.client_left.load(Ordering::SeqCst)
    }
}

fn phase(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|token| (*token).to_owned()).collect()
}

fn mount_completions(runtime: &Runtime, server: &MockServer, response: ResponseTemplate) {
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(response)
            .mount(server),
    );
}

fn models_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": MOCK_MODEL }] }))
}

/// Opens a plaintext directory whose config already points at `server`.
fn open_pointing_at(
    cx: &mut TestAppContext,
    server: &MockServer,
    environment: Environment,
) -> (Entity<AppView>, VisualTestContext) {
    let startup = plaintext_startup();
    let config = Config {
        api_url: Some(mock_backend_url(server)),
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (window, view) = open_app_in(cx, Config::default(), startup, environment);
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (view, visual)
}

fn open_settings(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes(OPEN_SETTINGS_KEYS);
    visual.run_until_parked();
}

/// Opens Settings and shows `section`.
fn open_settings_at(visual: &mut VisualTestContext, section: Section) {
    open_settings(visual);
    click(visual, section_selector(section));
}

fn settings_modal(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<SettingsModal> {
    view.read_with(visual, |view, _| {
        view.settings_modal().cloned().expect("Settings is open")
    })
}

fn choose_auth(visual: &mut VisualTestContext, kind: AuthKind) {
    pick(visual, AUTH_SELECTOR, auth_mode_selector(kind).to_owned());
}

fn row_shown(visual: &mut VisualTestContext, row: Row) -> bool {
    rendered(visual, leak(settings_row_selector(row))).is_some()
}

fn breadcrumb(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.breadcrumb())
}

fn settings_has_focus(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let settings = settings_modal(view, visual);
    visual.update(|window, cx| {
        settings
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    })
}

fn gear_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
    visual.update(|window, cx| sidebar.read(cx).settings_button_focus().is_focused(window))
}

fn type_into(visual: &mut VisualTestContext, selector: &'static str, text: &str) {
    click(visual, selector);
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input(text);
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
}

fn current_client(view: &Entity<AppView>, visual: &VisualTestContext) -> ApiClient {
    view.read_with(visual, |view, _| {
        view.client().cloned().expect("a client is built")
    })
}

#[gpui::test]
async fn the_gear_and_the_shortcut_open_settings_over_the_panes_and_escape_returns_to_the_gear(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    assert_eq!(rendered(&mut visual, SETTINGS_SELECTOR), None);

    click(&mut visual, SETTINGS_BUTTON_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert!(
        rendered(&mut visual, CHAT_SELECTOR).is_some(),
        "the panes stay behind the modal"
    );
    assert!(dialog_open(&mut visual));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert!(gear_focused(&view, &mut visual));

    let composer = view.read_with(&visual, |view, cx| view.chat().read(cx).composer_focus(cx));
    visual.update(|window, cx| window.focus(&composer, cx));
    open_settings(&mut visual);
    assert!(dialog_open(&mut visual));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    assert!(gear_focused(&view, &mut visual));

    open_settings(&mut visual);
    click(&mut visual, CLOSE_SELECTOR);
    assert!(!dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
}

#[gpui::test]
async fn slash_config_returns_to_the_composer_when_settings_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    submit(&mut visual, "/config");
    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn settings_with_the_sidebar_collapsed_returns_to_what_was_focused(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    view.update(&mut visual, |view, cx| view.toggle_sidebar(cx));
    focus_composer(&mut visual);

    open_settings(&mut visual);
    keys(&mut visual, "escape");

    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn settings_opens_on_its_search_field_and_traps_tab(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    type_text(&mut visual, "theme");
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "theme",
        "typing goes into the search field"
    );

    for section in [Section::General, Section::Connection] {
        click(&mut visual, section_selector(section));
        click(&mut visual, SEARCH_SELECTOR);
        for key in ["tab", "shift-tab"] {
            for press in 0..16 {
                keys(&mut visual, key);
                assert!(
                    settings_has_focus(&view, &mut visual),
                    "{key} number {press} left Settings in {section:?}"
                );
            }
        }
    }
}

#[gpui::test]
async fn the_filter_shortcut_returns_to_the_settings_search_field(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "tls");

    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "tls"
    );
}

const SECTION_ROWS: [(Section, &str, &[Row]); 5] = [
    (
        Section::General,
        "Settings / General",
        &[Row::SendWithEnter, Row::ShowThinking, Row::Theme],
    ),
    (
        Section::Connection,
        "Settings / Connection",
        &[
            Row::ApiUrl,
            Row::Authentication,
            Row::TlsSkipVerify,
            Row::TestConnection,
        ],
    ),
    (
        Section::Generation,
        "Settings / Generation",
        &[
            Row::DefaultPreset(PresetKind::Instruct),
            Row::DefaultPreset(PresetKind::Context),
            Row::DefaultPreset(PresetKind::Reasoning),
        ],
    ),
    (
        Section::DataSecurity,
        "Settings / Data & security",
        &[
            Row::Passkey,
            Row::BackUpNow,
            Row::BackupPoints,
            Row::BackupsEnabled,
            Row::Retention(RetentionNumber::KeepAllDays),
            Row::Retention(RetentionNumber::KeepDailyDays),
            Row::Retention(RetentionNumber::KeepWeeklyDays),
            Row::Retention(RetentionNumber::RebaseThresholdPercent),
            Row::Retention(RetentionNumber::RebaseHardCeiling),
        ],
    ),
    (
        Section::About,
        "Settings / About",
        &[Row::Version, Row::UpdateChannel],
    ),
];

#[gpui::test]
async fn each_rail_section_shows_its_rows_under_a_breadcrumb(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    assert_eq!(breadcrumb(&view, &visual), "Settings / General");

    for (section, trail, rows) in SECTION_ROWS {
        click(&mut visual, section_selector(section));
        assert_eq!(breadcrumb(&view, &visual), trail);
        assert!(rendered(&mut visual, BREADCRUMB_SELECTOR).is_some());
        for (_, _, others) in SECTION_ROWS {
            for row in others {
                assert_eq!(
                    row_shown(&mut visual, *row),
                    rows.contains(row),
                    "{row:?} in {section:?}"
                );
            }
        }
    }
}

#[gpui::test]
async fn the_settings_rail_moves_between_sections_with_the_arrow_keys(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::General);

    keys(&mut visual, "down down");
    assert_eq!(breadcrumb(&view, &visual), "Settings / Generation");
    keys(&mut visual, "up");
    assert_eq!(breadcrumb(&view, &visual), "Settings / Connection");
    assert!(row_shown(&mut visual, Row::ApiUrl));
}

#[gpui::test]
async fn general_describes_show_thinking_and_search_still_filters_settings(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    let title = "settings-title-Show thinking by default";
    let description = r#"settings-description-Expand "Thought for Ns" blocks when they arrive"#;
    let row = rendered(&mut visual, "settings-row-show-thinking").expect("thinking row is shown");
    let title_bounds = rendered(&mut visual, title).expect("thinking title is rendered");
    let description_bounds =
        rendered(&mut visual, description).expect("thinking description is rendered");
    assert!(row.top() <= title_bounds.top());
    assert!(title_bounds.bottom() <= description_bounds.top());
    assert!(description_bounds.bottom() <= row.bottom());

    type_text(&mut visual, "thinking");
    assert!(rendered(&mut visual, description).is_some());
    assert!(!row_shown(&mut visual, Row::SendWithEnter));
    assert!(!row_shown(&mut visual, Row::Theme));
}

#[gpui::test]
async fn settings_is_laid_out_as_its_design_frame(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    let mut shown = |selector: &'static str| {
        rendered(&mut visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"))
    };

    let dialog = shown("dialog-0");
    assert_eq!(dialog.size, size(px(820.), px(540.)));

    let nav = shown(NAV_SELECTOR);
    assert_eq!(nav.size, size(px(210.), px(538.)));
    assert_eq!(nav.left(), dialog.left() + px(1.));

    let search = shown(SEARCH_SELECTOR);
    assert_eq!(search.size, size(px(185.), px(32.)));
    assert_eq!(search.origin, nav.origin + point(px(12.), px(12.)));

    let general = shown(section_selector(Section::General));
    let connection = shown(section_selector(Section::Connection));
    assert_eq!(general.size, size(px(185.), px(33.)));
    assert_eq!(general.left(), search.left());
    assert_eq!(general.top(), search.bottom() + px(12.));
    assert_eq!(connection.top(), general.bottom() + px(2.));

    let close = shown(CLOSE_SELECTOR);
    assert_eq!(close.size, size(px(32.), px(32.)));
    assert_eq!(close.top(), nav.top() + px(12.));
    assert_eq!(close.right(), dialog.right() - px(1.) - px(20.));
    assert_eq!(shown(BREADCRUMB_SELECTOR).left(), nav.right() + px(20.));

    let heading = shown("settings-heading-Sessions");
    assert_eq!(heading.top(), nav.top() + px(56.) + px(8.));

    let enter = shown("settings-row-send-with-enter");
    let thinking = shown("settings-row-show-thinking");
    assert_eq!(enter.size, size(px(568.), px(60.)));
    assert_eq!(enter.left(), nav.right() + px(20.));
    assert_eq!(enter.top(), heading.bottom() + px(4.));
    assert_eq!(thinking.top(), enter.bottom() + px(4.));

    assert_eq!(shown(SEND_WITH_ENTER_SELECTOR).right(), enter.right());
    let theme = shown(THEME_SELECTOR);
    assert_eq!(theme.size, size(px(140.), px(32.)));
    assert_eq!(theme.right(), enter.right());
}

#[gpui::test]
async fn every_settings_row_without_a_note_fits_the_frames_row_height(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    for (section, _, rows) in SECTION_ROWS {
        click(&mut visual, section_selector(section));
        // A plaintext directory has no passkey to change, so that row also says why. The backup
        // point list is as tall as its points.
        for &row in rows
            .iter()
            .filter(|&&row| row != Row::Passkey && row != Row::BackupPoints)
        {
            let bounds =
                rendered(&mut visual, leak(settings_row_selector(row))).expect("row is shown");
            assert_eq!(bounds.size.height, px(60.), "{row:?}");
        }
    }
}

#[gpui::test]
async fn the_theme_select_lists_the_modes_in_the_frames_order_and_row_height(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    click(&mut visual, THEME_SELECTOR);

    let [light, dark, system] = [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System]
        .map(|mode| rendered(&mut visual, theme_mode_selector(mode)).expect("the mode is listed"));
    assert_eq!(dark.top() - light.top(), px(31.));
    assert_eq!(system.top() - dark.top(), px(31.));
}

#[gpui::test]
async fn the_send_with_enter_description_says_what_the_keys_do_now(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    let on = "settings-description-Shift+Enter inserts a new line";
    let off = "settings-description-Shift+Enter sends, and Enter inserts a new line";
    assert!(rendered(&mut visual, on).is_some());
    assert!(rendered(&mut visual, off).is_none());

    click(&mut visual, SEND_WITH_ENTER_SELECTOR);

    assert!(rendered(&mut visual, off).is_some());
    assert!(rendered(&mut visual, on).is_none());
}

const SECTION_HEADINGS: [(Section, &[&str]); 5] = [
    (Section::General, &["settings-heading-Sessions"]),
    (
        Section::Connection,
        &[
            "settings-heading-Server",
            "settings-heading-Authentication",
            "settings-heading-Verification",
        ],
    ),
    (Section::Generation, &["settings-heading-Default presets"]),
    (
        Section::DataSecurity,
        &[
            "settings-heading-Encryption",
            "settings-heading-Backups",
            "settings-heading-Retention",
        ],
    ),
    (Section::About, &["settings-heading-This build"]),
];

#[gpui::test]
async fn each_settings_section_groups_its_rows_under_headings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    for (section, headings) in SECTION_HEADINGS {
        click(&mut visual, section_selector(section));
        for (_, others) in SECTION_HEADINGS {
            for heading in others {
                assert_eq!(
                    rendered(&mut visual, heading).is_some(),
                    headings.contains(heading),
                    "{heading} in {section:?}"
                );
            }
        }
    }

    click(&mut visual, section_selector(Section::General));
    let heading = rendered(&mut visual, "settings-heading-Sessions").expect("heading is rendered");
    let first = rendered(&mut visual, "settings-row-send-with-enter").expect("row is shown");
    assert!(heading.bottom() <= first.top());

    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "tls");
    assert!(rendered(&mut visual, "settings-heading-Verification").is_some());
    assert!(rendered(&mut visual, "settings-heading-Server").is_none());
}

#[gpui::test]
async fn searching_filters_rows_across_sections_and_the_breadcrumb_follows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    type_text(&mut visual, "preset");
    assert_eq!(breadcrumb(&view, &visual), "Settings / Generation");
    assert!(row_shown(
        &mut visual,
        Row::DefaultPreset(PresetKind::Instruct)
    ));
    assert!(!row_shown(&mut visual, Row::Theme));

    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "VER");
    assert!(
        row_shown(&mut visual, Row::TlsSkipVerify),
        "any case matches"
    );
    assert!(
        row_shown(&mut visual, Row::Version),
        "sections are combined"
    );
    assert!(!row_shown(&mut visual, Row::ApiUrl));
    assert_eq!(
        breadcrumb(&view, &visual),
        "Settings / Connection",
        "the selection moves to the first section with a match"
    );

    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "no such setting");
    assert!(rendered(&mut visual, EMPTY_SEARCH_SELECTOR).is_some());

    click(&mut visual, section_selector(Section::About));
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "",
        "choosing a section ends the search"
    );
    assert_eq!(breadcrumb(&view, &visual), "Settings / About");
    assert!(row_shown(&mut visual, Row::UpdateChannel));
}

#[gpui::test]
async fn a_search_that_matches_the_open_section_keeps_it_selected(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::About);
    keys(&mut visual, filter_shortcut());

    type_text(&mut visual, "ver");

    assert_eq!(breadcrumb(&view, &visual), "Settings / About");
}

#[gpui::test]
async fn the_default_preset_selects_list_names_save_identities_and_shape_the_next_prompt(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &mock_backend_url(&server), &[]);
    let chatml = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id;
    open_settings_at(&mut visual, Section::Generation);
    let settings = settings_modal(&view, &visual);
    assert_eq!(
        settings.read_with(&visual, |s, _| s
            .preset_names(PresetKind::Reasoning)
            .to_vec()),
        ["DeepSeek", "Off"]
    );
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.chosen_preset(PresetKind::Instruct, cx)),
        Some(DEFAULT_INSTRUCT_PRESET_ID)
    );

    for (kind, id) in [
        (PresetKind::Instruct, chatml),
        (PresetKind::Context, DEFAULT_CONTEXT_PRESET_ID),
        (PresetKind::Reasoning, DEEPSEEK_REASONING_PRESET_ID),
    ] {
        pick(
            &mut visual,
            preset_select_selector(kind),
            preset_option_selector(id),
        );
        assert_eq!(
            settings.read_with(&visual, |s, cx| s.chosen_preset(kind, cx)),
            Some(id)
        );
    }

    let saved = saved_config();
    assert_eq!(saved.instruct_preset, Some(chatml.to_string()));
    assert_eq!(
        saved.reasoning_preset,
        Some(DEEPSEEK_REASONING_PRESET_ID.to_string())
    );
    keys(&mut visual, "escape");
    send_message(&view, &mut visual, "hi");
    let prompts = completion_prompts(&runtime, &server);
    assert!(prompts[0].contains("<|im_start|>"), "{}", prompts[0]);
}

#[gpui::test]
async fn a_long_preset_name_stays_on_one_line_inside_its_option(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE instruct_presets SET name = 'A preset name far longer than the select ' || name",
            [],
        )
        .expect("the names are lengthened");
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::Generation);

    click(&mut visual, preset_select_selector(PresetKind::Instruct));

    let option_selector = preset_option_selector(DEFAULT_INSTRUCT_PRESET_ID);
    let option = bounds_of(&mut visual, leak(option_selector.clone()));
    let title = bounds_of(&mut visual, leak(option_title_selector(&option_selector)));
    assert!(
        title.left() >= option.left() && title.right() <= option.right(),
        "{title:?} {option:?}"
    );
    assert!(
        title.top() >= option.top() && title.bottom() <= option.bottom(),
        "{title:?} {option:?}"
    );
}

#[gpui::test]
async fn an_instruct_preset_chosen_in_the_saved_config_shapes_the_next_turn_without_a_restart(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &mock_backend_url(&server), &[]);
    send_message(&view, &mut visual, "first");
    let chatml = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id;

    adamantine_config::save(&Config {
        instruct_preset: Some(chatml.to_string()),
        ..saved_config()
    })
    .expect("config is saved");
    send_message(&view, &mut visual, "second");

    let prompts = completion_prompts(&runtime, &server);
    assert!(!prompts[0].contains("<|im_start|>"), "{}", prompts[0]);
    assert!(prompts[1].contains("<|im_start|>"), "{}", prompts[1]);
}

#[gpui::test]
async fn the_send_with_enter_switch_starts_on_saves_and_changes_what_the_composer_does(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    open_settings(&mut visual);
    let settings = settings_modal(&view, &visual);
    assert!(settings.read_with(&visual, |s, _| s.sends_with_enter()));

    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    assert!(!settings.read_with(&visual, |s, _| s.sends_with_enter()));
    assert!(!saved_config().composer.send_with_enter);
    keys(&mut visual, "escape");
    type_message(&mut visual, "one");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(composer_text(&view, &visual), "one\n");
    assert_eq!(stored_messages(&id), Vec::new());

    open_settings(&mut visual);
    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    assert!(saved_config().composer.send_with_enter);
    keys(&mut visual, "escape");
    focus_composer(&mut visual);
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "two");
    press_shift_enter(&mut visual);
    assert_eq!(composer_text(&view, &visual), "two\n");
    assert_eq!(stored_messages(&id), Vec::new());
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
}

#[gpui::test]
async fn about_shows_the_version_and_update_channel_of_this_build(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::About);

    let about = settings_modal(&view, &visual).read_with(&visual, |s, _| s.about().clone());

    assert_eq!(about.version, "4.0.0");
    assert_eq!(about.channel, DEV_CHANNEL);
}

#[gpui::test]
async fn a_value_typed_but_not_entered_is_saved_when_settings_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    click(&mut visual, Field::ApiUrl.selector());
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "http://left-in-place.test/v1");

    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert_eq!(
        saved_config().api_url.as_deref(),
        Some("http://left-in-place.test/v1")
    );
    assert_eq!(
        current_client(&view, &visual).base_url(),
        "http://left-in-place.test/v1"
    );
}

#[gpui::test]
async fn enter_on_a_focused_settings_button_activates_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    // From the search field: the rail, then the Close button.
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);

    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn a_bearer_token_chosen_in_settings_is_sent_with_the_next_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header(
                "authorization",
                format!("Bearer {BEARER_TOKEN}").as_str(),
            ))
            .respond_with(models_response())
            .mount(&server),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    let unauthenticated = current_client(&view, &visual);
    assert!(
        runtime
            .block_on(unauthenticated.fetch_model_name())
            .is_err(),
        "the mock only answers requests carrying the token"
    );

    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    type_into(&mut visual, Field::BearerToken.selector(), BEARER_TOKEN);

    assert_eq!(
        saved_config().auth,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned()
        }
    );
    let rebuilt = current_client(&view, &visual);
    assert_eq!(
        runtime
            .block_on(rebuilt.fetch_model_name())
            .expect("the rebuilt client carries the token"),
        MOCK_MODEL
    );
}

/// Presses "Test connection" and returns the report once it has arrived.
fn test_the_connection(view: &Entity<AppView>, visual: &mut VisualTestContext) -> ConnectionTest {
    let settings = settings_modal(view, visual);
    click(visual, TEST_CONNECTION_SELECTOR);
    wait_until(visual, |visual| {
        matches!(
            settings.read_with(visual, |s, _| s.connection_test().clone()),
            ConnectionTest::Done(_)
        )
    });
    settings.read_with(visual, |s, _| s.connection_test().clone())
}

fn reachable() -> ConnectionTest {
    ConnectionTest::Done(ConnectionReport::Reachable {
        model: MOCK_MODEL.to_owned(),
    })
}

/// Serves the model list only to requests that satisfy `credential`, then chooses `kind` in
/// Settings, types `fields` and checks that the connection test and the saved config carry them.
fn auth_typed_in_settings_is_sent_with_requests(
    cx: &mut TestAppContext,
    credential: impl Match + 'static,
    kind: AuthKind,
    fields: &[(Field, &str)],
    saved: Auth,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(credential)
            .respond_with(models_response())
            .mount(&server),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    assert!(
        test_the_connection(&view, &mut visual) != reachable(),
        "the mock only answers requests carrying the credential"
    );

    choose_auth(&mut visual, kind);
    for (field, text) in fields {
        type_into(&mut visual, field.selector(), text);
    }

    assert_eq!(saved_config().auth, saved);
    assert_eq!(test_the_connection(&view, &mut visual), reachable());
}

#[gpui::test]
async fn basic_auth_typed_in_settings_is_sent_with_requests(cx: &mut TestAppContext) {
    auth_typed_in_settings_is_sent_with_requests(
        cx,
        basic_auth("alice", BEARER_TOKEN),
        AuthKind::Basic,
        &[
            (Field::BasicUsername, "alice"),
            (Field::BasicPassword, BEARER_TOKEN),
        ],
        Auth::Basic {
            username: "alice".to_owned(),
            password: BEARER_TOKEN.to_owned(),
        },
    );
}

#[gpui::test]
async fn a_custom_header_typed_in_settings_is_sent_with_requests(cx: &mut TestAppContext) {
    auth_typed_in_settings_is_sent_with_requests(
        cx,
        header("x-api-key", BEARER_TOKEN),
        AuthKind::Header,
        &[
            (Field::HeaderName, "x-api-key"),
            (Field::HeaderValue, BEARER_TOKEN),
        ],
        Auth::Header {
            name: "x-api-key".to_owned(),
            value: BEARER_TOKEN.to_owned(),
        },
    );
}

#[gpui::test]
async fn a_query_parameter_typed_in_settings_is_sent_with_requests(cx: &mut TestAppContext) {
    auth_typed_in_settings_is_sent_with_requests(
        cx,
        query_param("api_key", BEARER_TOKEN),
        AuthKind::Query,
        &[
            (Field::QueryName, "api_key"),
            (Field::QueryValue, BEARER_TOKEN),
        ],
        Auth::Query {
            name: "api_key".to_owned(),
            value: BEARER_TOKEN.to_owned(),
        },
    );
}

#[gpui::test]
async fn a_field_left_by_pressing_test_connection_is_saved_before_the_test(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header(
                "authorization",
                format!("Bearer {BEARER_TOKEN}").as_str(),
            ))
            .respond_with(models_response())
            .mount(&server),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    click(&mut visual, Field::BearerToken.selector());
    visual.simulate_input(BEARER_TOKEN);
    visual.run_until_parked();
    assert_ne!(
        saved_config().auth,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned()
        },
        "typing alone saves nothing"
    );

    let report = test_the_connection(&view, &mut visual);

    assert_eq!(report, reachable());
    assert_eq!(
        saved_config().auth,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned()
        }
    );
}

#[gpui::test]
async fn every_auth_mode_shows_its_own_fields(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let expectations = [
        (AuthKind::None, vec![]),
        (
            AuthKind::Basic,
            vec![Field::BasicUsername, Field::BasicPassword],
        ),
        (AuthKind::Bearer, vec![Field::BearerToken]),
        (
            AuthKind::Header,
            vec![Field::HeaderName, Field::HeaderValue],
        ),
        (AuthKind::Query, vec![Field::QueryName, Field::QueryValue]),
    ];

    for (kind, shown) in expectations {
        choose_auth(&mut visual, kind);
        assert_eq!(saved_config().auth.kind(), kind);
        for field in Field::AUTH {
            assert_eq!(
                rendered(&mut visual, field.selector()).is_some(),
                shown.contains(&field),
                "{field:?} under {kind}"
            );
        }
    }
}

#[gpui::test]
async fn secret_fields_are_masked_and_url_is_not(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    assert!(!settings.read_with(&visual, |s, cx| s.is_masked(Field::ApiUrl, cx)));
    for field in [
        Field::BasicPassword,
        Field::BearerToken,
        Field::HeaderValue,
        Field::QueryValue,
    ] {
        assert!(
            settings.read_with(&visual, |s, cx| s.is_masked(field, cx)),
            "{field:?}"
        );
    }
}

#[gpui::test]
async fn test_connection_reports_the_model_on_success(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);
    assert_eq!(
        settings.read_with(&visual, |s, _| s.connection_test().clone()),
        ConnectionTest::Idle
    );

    click(&mut visual, TEST_CONNECTION_SELECTOR);
    wait_until(&mut visual, |visual| {
        !matches!(
            settings.read_with(visual, |s, _| s.connection_test().clone()),
            ConnectionTest::Running
        )
    });

    let test = settings.read_with(&visual, |s, _| s.connection_test().clone());
    assert_eq!(
        test,
        ConnectionTest::Done(ConnectionReport::Reachable {
            model: MOCK_MODEL.to_owned()
        })
    );
    assert!(
        test.message()
            .expect("a result is shown")
            .contains(MOCK_MODEL)
    );
}

#[gpui::test]
async fn test_connection_reports_the_url_and_status_on_failure(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(
        &runtime,
        &server,
        ResponseTemplate::new(401).set_body_string("no key"),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    click(&mut visual, TEST_CONNECTION_SELECTOR);
    wait_until(&mut visual, |visual| {
        !matches!(
            settings.read_with(visual, |s, _| s.connection_test().clone()),
            ConnectionTest::Running
        )
    });

    let message = settings
        .read_with(&visual, |s, _| s.connection_test().message())
        .expect("a result is shown");
    assert!(
        message.contains(&format!("{}/models", mock_backend_url(&server))),
        "{message}"
    );
    assert!(message.contains("401"), "{message}");
}

#[gpui::test]
async fn a_url_set_by_the_environment_is_read_only_and_names_the_variable(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let environment = Environment::from_lookup(|name| {
        (name == "ADAMANTINE_API_URL").then(|| "http://from-env.test/v1".to_owned())
    });
    let (window, view) = open_app_in(cx, Config::default(), plaintext_startup(), environment);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    let shown = settings.read_with(&visual, |s, cx| s.field(Field::ApiUrl, cx));
    assert_eq!(shown.value, "http://from-env.test/v1");
    assert_eq!(
        shown.locked_by.as_deref(),
        Some("Set by ADAMANTINE_API_URL")
    );

    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        "http://typed.test/v1",
    );

    let after = settings.read_with(&visual, |s, cx| s.field(Field::ApiUrl, cx));
    assert_eq!(after.value, "http://from-env.test/v1");
    assert_eq!(saved_config().api_url, None);
    assert_eq!(
        current_client(&view, &visual).base_url(),
        "http://from-env.test/v1"
    );
}

#[gpui::test]
async fn editing_the_url_saves_it_and_rebuilds_the_client(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        "http://typed.test/v1",
    );

    assert_eq!(
        saved_config().api_url.as_deref(),
        Some("http://typed.test/v1")
    );
    assert_eq!(
        current_client(&view, &visual).base_url(),
        "http://typed.test/v1"
    );
}

#[gpui::test]
async fn an_invalid_url_is_refused_inline_and_not_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    type_into(&mut visual, Field::ApiUrl.selector(), "not a url");

    let error = settings
        .read_with(&visual, |s, _| s.error().map(str::to_owned))
        .expect("the refusal is shown");
    assert!(error.contains("api_url"), "{error}");
    assert_eq!(saved_config().api_url, None);
    let shown = settings.read_with(&visual, |s, cx| s.field(Field::ApiUrl, cx));
    assert_eq!(shown.value, "http://localhost:5001/v1");
}

#[gpui::test]
async fn skipping_tls_verification_is_saved_when_ticked(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    click(&mut visual, TLS_SELECTOR);

    assert!(saved_config().tls_skip_verify);
}

#[gpui::test]
async fn the_theme_mode_chosen_in_settings_applies_live_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    pick(
        &mut visual,
        THEME_SELECTOR,
        theme_mode_selector(ThemeMode::Dark).to_owned(),
    );

    assert_eq!(
        visual.update(|_, cx| Theme::global(cx).mode),
        ToolkitThemeMode::Dark
    );
    assert_eq!(saved_config().appearance.theme_mode, ThemeMode::Dark);
    assert_eq!(
        view.read_with(&visual, |v, _| v.theme_mode()),
        ThemeMode::Dark
    );
}

fn open_with_saved_auth(
    cx: &mut TestAppContext,
    auth: Auth,
) -> (Entity<AppView>, VisualTestContext) {
    let startup = plaintext_startup();
    adamantine_config::save(&Config {
        auth,
        ..Config::default()
    })
    .expect("config is saved");
    let (window, view) = open_app_in(cx, Config::default(), startup, Environment::default());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::Connection);
    (view, visual)
}

fn saved_config_text() -> String {
    std::fs::read_to_string(adamantine_config::config_path()).expect("config.toml is readable")
}

#[gpui::test]
async fn cancelling_a_mode_switch_keeps_the_saved_credentials(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let bearer = Auth::Bearer {
        token: BEARER_TOKEN.to_owned(),
    };
    let (view, mut visual) = open_with_saved_auth(cx, bearer.clone());
    let before = saved_config_text();

    choose_auth(&mut visual, AuthKind::None);

    assert!(dialog_open(&mut visual), "the switch asks first");
    assert_eq!(saved_config_text(), before);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert_eq!(rendered(&mut visual, SWITCH_AUTH_DIALOG_SELECTOR), None);
    assert_eq!(saved_config_text(), before);
    assert_eq!(saved_config().auth, bearer);
    assert!(rendered(&mut visual, Field::BearerToken.selector()).is_some());
    let settings = settings_modal(&view, &visual);
    let shown = settings.read_with(&visual, |s, cx| s.field(Field::BearerToken, cx));
    assert_eq!(shown.value, BEARER_TOKEN);
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.selected_auth(cx)),
        Some(AuthKind::Bearer),
        "the select goes back to the saved mode"
    );
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

#[gpui::test]
async fn confirming_a_mode_switch_deletes_the_saved_credentials(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_saved_auth(
        cx,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned(),
        },
    );
    let settings = settings_modal(&view, &visual);

    choose_auth(&mut visual, AuthKind::None);
    assert!(dialog_open(&mut visual));
    let warning = settings
        .read_with(&visual, |s, _| s.pending_auth_switch().map(str::to_owned))
        .expect("the dialog names what is lost");
    assert!(warning.contains("Bearer"), "{warning}");
    confirm_dialog(&mut visual);

    assert_eq!(rendered(&mut visual, SWITCH_AUTH_DIALOG_SELECTOR), None);
    assert_eq!(saved_config().auth, Auth::None);
    assert_eq!(rendered(&mut visual, Field::BearerToken.selector()), None);
}

#[gpui::test]
async fn switching_away_from_a_mode_without_secrets_is_immediate(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_saved_auth(
        cx,
        Auth::Bearer {
            token: String::new(),
        },
    );

    choose_auth(&mut visual, AuthKind::Basic);

    assert_eq!(rendered(&mut visual, SWITCH_AUTH_DIALOG_SELECTOR), None);
    assert_eq!(saved_config().auth.kind(), AuthKind::Basic);
}

#[gpui::test]
async fn an_invalid_header_name_is_refused_inline_and_not_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_saved_auth(
        cx,
        Auth::Header {
            name: String::new(),
            value: String::new(),
        },
    );
    let before = saved_config_text();

    type_into(&mut visual, Field::HeaderName.selector(), "bad name");

    let settings = settings_modal(&view, &visual);
    let error = settings
        .read_with(&visual, |s, _| s.error().map(str::to_owned))
        .expect("the refusal is shown");
    assert!(error.contains("auth.header_name"), "{error}");
    assert_eq!(saved_config_text(), before);
}

fn in_memory_store() -> Arc<InMemoryCredentialStore> {
    Arc::new(InMemoryCredentialStore::new())
}

/// A config whose directory has a remembered device, which is when the credential store is used.
fn remembering_config() -> Config {
    let mut config = Config::default();
    config.unlock.remember_device = true;
    config
}

fn open_with_store(
    cx: &mut TestAppContext,
    startup: Startup,
    store: &Arc<InMemoryCredentialStore>,
    askpass: Option<PathBuf>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    open_with_config(cx, Config::default(), startup, store, askpass)
}

fn open_with_config(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    store: &Arc<InMemoryCredentialStore>,
    askpass: Option<PathBuf>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let store: Arc<dyn CredentialStore> = store.clone();
    let (window, view) = open_app_configured(
        cx,
        config,
        startup,
        dev_update_check(),
        askpass,
        Environment::default(),
        Some(store),
    );
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (window, view, visual)
}

fn relaunch_with_store(
    cx: &mut TestAppContext,
    store: &Arc<InMemoryCredentialStore>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let startup = launch::acquire(&Target::explicit(adamantine_config::data_dir()));
    open_with_config(cx, saved_config(), startup, store, None)
}

fn remembered_account() -> String {
    remembered_device::account(&adamantine_config::data_dir()).expect("the directory resolves")
}

fn remembered_entry_exists(store: &InMemoryCredentialStore) -> bool {
    store
        .get(&remembered_account())
        .expect("the store answers")
        .is_some()
}

/// Unlocks with the typed passkey while "Remember on this device" is checked.
fn unlock_remembering(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    click(visual, REMEMBER_SELECTOR);
    assert!(unlock_screen(view, visual).read_with(visual, |screen, _| screen.remember()));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(visual, |visual| showing_layout(view, visual));
}

#[gpui::test]
async fn the_unlock_screen_offers_to_remember_the_device_and_says_what_that_stores(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert!(rendered(&mut visual, REMEMBER_SELECTOR).is_some());
    assert!(rendered(&mut visual, REMEMBER_NOTE_SELECTOR).is_some());
    assert!(!unlock_screen(&view, &visual).read_with(&visual, |screen, _| screen.remember()));
    if cfg!(target_os = "linux") {
        assert_eq!(
            REMEMBER_NOTE,
            "Any program you run can read the remembered keys from the system keyring."
        );
    }
}

#[gpui::test]
async fn a_screen_without_a_credential_store_does_not_offer_to_remember(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, REMEMBER_SELECTOR), None);
}

#[gpui::test]
async fn unlocking_without_the_checkbox_remembers_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(!remembered_entry_exists(&store));
}

#[gpui::test]
async fn remembering_on_unlock_lets_the_next_launch_open_straight_into_the_layout(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    assert!(remembered_entry_exists(&store));
    assert!(
        saved_config().unlock.remember_device,
        "the opt-in is recorded"
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
}

#[gpui::test]
async fn the_chat_connects_after_a_remembered_device_unlocks_like_after_a_typed_unlock(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Hello", " again"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    adamantine_config::save(&Config {
        api_url: Some(mock_backend_url(&server)),
        ..Config::default()
    })
    .expect("config is saved");
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    new_blank_chat(&mut visual);
    type_message(&mut visual, "Are you there?");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Are you there?".to_owned()),
            (Role::Assistant, "Hello again".to_owned())
        ]
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn remembering_on_first_run_lets_the_next_launch_open_straight_into_the_layout(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, first_run_startup(), &store, None);
    assert!(rendered(&mut visual, REMEMBER_NOTE_SELECTOR).is_some());
    let screen = first_run_screen(&view, &visual);
    click(&mut visual, REMEMBER_SELECTOR);
    assert!(screen.read_with(&visual, |screen, _| screen.remember()));
    let passkey_field = screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx));
    visual.update(|window, cx| passkey_field.focus(window, cx));
    visual.simulate_input(PASSKEY);
    let confirmation = screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx));
    visual.update(|window, cx| confirmation.focus(window, cx));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    assert!(remembered_entry_exists(&store));
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
}

#[gpui::test]
async fn a_stale_entry_shows_its_reason_on_the_unlock_screen_and_typing_still_works(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let startup = encrypted_dir_startup();
    store
        .set(&remembered_account(), &[2])
        .expect("the entry is written");
    let (_window, view, mut visual) =
        open_with_config(cx, remembering_config(), startup, &store, None);

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let note = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(note.starts_with("Remembered device not used: "), "{note}");
    assert!(note.contains("unknown format version (2)"), "{note}");
    assert!(rendered(&mut visual, UNLOCK_ERROR_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
    assert!(
        remembered_entry_exists(&store),
        "the stale entry is left in place"
    );

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(60));
    assert_toast_mentions(
        &feedback,
        &["Remembered device not used: ", "unknown format version (2)"],
    );
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

#[gpui::test]
async fn an_unavailable_credential_store_is_reported_and_typing_still_works(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store: Arc<InMemoryCredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"));
    let (_window, view, mut visual) = open_with_config(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        &store,
        None,
    );

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let note = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(note.contains("unavailable"), "{note}");
    assert!(note.contains("no Secret Service"), "{note}");
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    visual.dispatch_action(ForgetThisDevice);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    let condition = rendered(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR).unwrap();
    let failure = rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR).unwrap();
    let (window_width, toast_width) = visual.update(|window, cx| {
        (
            window.viewport_size().width,
            Theme::global(cx).notification.width,
        )
    });
    assert_eq!(toast_width, px(360.));
    assert!(condition.left() > window_width - toast_width);
    assert!(failure.left() > window_width - toast_width);
    assert!(condition.bottom() <= failure.top() || failure.bottom() <= condition.top());
    assert_eq!(toast_count(&mut visual), 2);
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remove the stored key",
        &[
            "may remain in the system credential store",
            "no Secret Service",
        ],
    );
}

#[gpui::test]
async fn a_missing_remembered_entry_offers_settings_after_unlocking(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_, view, mut visual) = open_with_config(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        &store,
        None,
    );
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    let reason = unlock_error(&view, &visual).unwrap();
    assert!(reason.contains("no remembered entry found"), "{reason}");

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
}

#[gpui::test]
async fn an_app_without_a_configured_credential_store_offers_settings_after_unlocking(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
}

#[gpui::test]
async fn forgetting_this_device_deletes_the_entry_and_the_next_launch_asks_for_the_passkey(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    assert!(remembered_entry_exists(&store));

    visual.dispatch_action(ForgetThisDevice);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    assert_toast_text(
        &feedback,
        "This device is forgotten. The passkey is needed to unlock next time.",
    );
    assert_eq!(rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR), None);
    advance_feedback_clock(&visual, Duration::from_secs(10));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0, "success times out");
    assert!(!remembered_entry_exists(&store));
    assert!(
        !saved_config().unlock.remember_device,
        "the opt-in is withdrawn"
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
    assert_eq!(unlock_error(&view, &visual), None);
}

#[gpui::test]
async fn a_remembered_device_that_cannot_be_saved_says_so_after_unlocking(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store: Arc<InMemoryCredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("keychain locked"));
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    unlock_remembering(&view, &mut visual);

    visual.executor().advance_clock(Duration::from_secs(60));
    visual.run_until_parked();
    assert_toast_text(&feedback, "Could not remember this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remember this device",
        &["keychain locked"],
    );

    assert_eq!(
        toast_count(&mut visual),
        1,
        "opening Details keeps the toast"
    );
    assert!(
        !saved_config().unlock.remember_device,
        "nothing was remembered"
    );
}

#[gpui::test]
async fn a_directory_that_never_opted_in_never_consults_the_credential_store(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store: Arc<InMemoryCredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"));
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(unlock_error(&view, &visual), None);
    assert_eq!(toast_count(&mut visual), 0);
    assert!(!showing_layout(&view, &visual));
}

#[gpui::test]
async fn settings_offers_forget_this_device_only_when_one_is_remembered(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(rendered(&mut visual, FORGET_DEVICE_SELECTOR), None);
}

#[gpui::test]
async fn forgetting_this_device_in_settings_makes_the_next_launch_ask_for_the_passkey(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    open_settings_at(&mut visual, Section::DataSecurity);
    assert!(rendered(&mut visual, FORGET_DEVICE_SELECTOR).is_some());

    click(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);

    assert!(!remembered_entry_exists(&store));
    assert_eq!(
        rendered(&mut visual, FORGET_DEVICE_SELECTOR),
        None,
        "there is nothing left to forget"
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
}

fn corrupt_config() {
    std::fs::write(adamantine_config::config_path(), "not = = toml")
        .expect("config is overwritten");
}

#[gpui::test]
async fn a_device_that_cannot_be_recorded_is_removed_from_the_store_again(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    corrupt_config();

    unlock_remembering(&view, &mut visual);

    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert!(
        !remembered_entry_exists(&store),
        "keys that will never be used must not stay in the credential store"
    );
    assert_toast_text(&feedback, "Could not remember this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remember this device",
        &["keys were removed from the credential store", "config.toml"],
    );
}

fn unavailable_store() -> Arc<InMemoryCredentialStore> {
    Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"))
}

#[gpui::test]
async fn forgetting_with_an_unavailable_store_turns_remembering_off_and_says_the_entry_may_remain(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = unavailable_store();
    let startup = encrypted_dir_startup();
    adamantine_config::save(&remembering_config()).expect("config is saved");
    let (window, view, mut visual) = open_with_config(cx, saved_config(), startup, &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    click(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert!(!saved_config().unlock.remember_device);
    assert_eq!(rendered(&mut visual, FORGET_DEVICE_SELECTOR), None);
    assert_toast_text(&feedback, "Could not remove the stored key");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remove the stored key",
        &[
            "no longer remembered",
            "may remain in the system credential store",
            "remove it there",
            remembered_device::SERVICE,
            "no Secret Service",
        ],
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert_eq!(unlock_error(&view, &visual), None);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        rendered(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR),
        None,
        "the notice does not come back"
    );
}

#[gpui::test]
async fn forgetting_with_an_unavailable_store_keeps_remembering_when_the_setting_cannot_be_written(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = unavailable_store();
    let (_window, view, mut visual) = open_with_config(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        &store,
        None,
    );
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    open_settings_at(&mut visual, Section::DataSecurity);
    corrupt_config();

    click(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert!(
        rendered(&mut visual, FORGET_DEVICE_SELECTOR).is_some(),
        "the device is still remembered"
    );
    assert_toast_text(&feedback, "Could not forget this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &feedback,
        "Could not forget this device",
        &[
            "entry is still in the credential store",
            "no Secret Service",
            "setting was not updated",
            "config.toml",
        ],
    );
}

#[gpui::test]
async fn forgetting_when_the_setting_cannot_be_updated_says_the_entry_is_gone_but_the_setting_stayed(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    corrupt_config();

    visual.dispatch_action(ForgetThisDevice);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });

    assert!(!remembered_entry_exists(&store));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_toast_text(&feedback, "Could not forget this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not forget this device",
        &[
            "entry was removed from the credential store",
            "setting was not updated",
        ],
    );
}

/// Unlocks an encrypted directory, opens Settings and starts a passkey change there.
fn open_passkey_form_in_settings(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    (view, visual)
}

#[gpui::test]
async fn change_passkey_opens_in_place_in_settings_and_back_returns_to_its_button(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);

    assert!(rendered(&mut visual, PASSKEY_DIALOG_SELECTOR).is_some());
    assert_eq!(
        breadcrumb(&view, &visual),
        "Settings / Data & security / Change passkey"
    );
    assert!(
        !row_shown(&mut visual, Row::Passkey),
        "the form takes the rows' place"
    );

    click(&mut visual, SETTINGS_BACK_SELECTOR);

    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    assert_eq!(rendered(&mut visual, PASSKEY_DIALOG_SELECTOR), None);
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    activate_focused(&mut visual);
    assert!(
        view.read_with(&visual, |view, _| view.passkey_dialog().is_some()),
        "the focus is back on Change passkey"
    );
}

#[gpui::test]
async fn escape_leaves_the_passkey_form_and_then_closes_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);
    type_text(&mut visual, "typed into the current passkey");

    keys(&mut visual, "escape");

    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert!(settings_has_focus(&view, &mut visual));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn tab_stays_in_settings_while_it_shows_the_passkey_form(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);

    for key in ["tab", "shift-tab"] {
        for press in 0..8 {
            keys(&mut visual, key);
            assert!(
                settings_has_focus(&view, &mut visual),
                "{key} number {press} left Settings"
            );
        }
    }
}

/// An empty credential store whose deletions wait to be released. A passkey change deletes the
/// remembered device's entry, so this holds one in flight.
#[derive(Debug)]
struct HeldDeleteStore {
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl CredentialStore for HeldDeleteStore {
    fn get(&self, _account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        Ok(None)
    }

    fn set(&self, _account: &str, _secret: &[u8]) -> Result<(), CredentialStoreError> {
        Ok(())
    }

    fn delete(&self, _account: &str) -> Result<(), CredentialStoreError> {
        // A dropped sender releases too, so a failing test does not leave the thread waiting.
        let _released = self
            .release
            .lock()
            .expect("the release channel is not poisoned")
            .recv();
        Ok(())
    }
}

#[gpui::test]
async fn a_passkey_changed_in_settings_cannot_be_abandoned_midway_and_returns_to_the_rows(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (release, held) = std::sync::mpsc::channel();
    let store = Arc::new(HeldDeleteStore {
        release: std::sync::Mutex::new(held),
    });
    let (window, view) = open_app_configured(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        dev_update_check(),
        None,
        Environment::default(),
        Some(store),
    );
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    let form = passkey_form(&view, &visual);

    click(&mut visual, CHANGE_PASSKEY_SELECTOR);
    keys(&mut visual, "escape");
    click(&mut visual, SETTINGS_BACK_SELECTOR);
    click(&mut visual, CLOSE_SELECTOR);
    assert!(form.read_with(&visual, |form, _| form.is_busy()));
    assert!(rendered(&mut visual, PASSKEY_DIALOG_SELECTOR).is_some());
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::PasskeyChange)
    );

    release.send(()).expect("the store is waiting");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.passkey_dialog().is_none())
    });
    visual.run_until_parked();
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert!(row_shown(&mut visual, Row::Passkey));
    view.read_with(&visual, |view, _| {
        assert_eq!(view.data_dir(), Some(data_dir.path()));
        assert!(view.database().is_some());
        assert!(view.keys().is_some());
    });
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[derive(Debug)]
struct PanickingDeleteStore;

impl CredentialStore for PanickingDeleteStore {
    fn get(&self, _account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        Ok(None)
    }

    fn set(&self, _account: &str, _secret: &[u8]) -> Result<(), CredentialStoreError> {
        Ok(())
    }

    fn delete(&self, _account: &str) -> Result<(), CredentialStoreError> {
        panic!("simulated credential-store panic during a passkey change");
    }
}

#[gpui::test]
async fn a_passkey_change_worker_panic_shows_the_fatal_screen_and_releases_the_lock(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (window, view) = open_app_configured(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        dev_update_check(),
        None,
        Environment::default(),
        Some(Arc::new(PanickingDeleteStore)),
    );
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    click(&mut visual, CHANGE_PASSKEY_SELECTOR);

    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            matches!(view.screen(), Screen::Error(screen)
                if screen.read(cx).message().contains("The passkey change worker failed"))
        })
    });
    assert!(!dialog_open(&mut visual));
    WriterLock::acquire(data_dir.path()).expect("the failed worker released the writer lock");
}

#[gpui::test]
async fn an_unencrypted_directory_locks_change_passkey_with_the_reason(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);

    let reason =
        settings_modal(&view, &visual).read_with(&visual, |s, _| s.locked_reason(Row::Passkey));
    assert_eq!(
        reason.as_deref(),
        Some("This data directory is not encrypted, so there is no passkey to change.")
    );
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
}

/// The ids of the backup points `index.json` holds, newest first.
fn indexed_points_newest_first() -> Vec<String> {
    let index = adamantine_backup::index::load_index(
        &adamantine_config::data_dir()
            .join("backups")
            .join("index.json"),
    )
    .expect("the backup index reads");
    index
        .entries
        .into_iter()
        .rev()
        .map(|entry| entry.id)
        .collect()
}

/// The backup points Settings lists, as their ids and key statuses.
fn listed_points(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<(String, String)> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        let listed = settings
            .backup_points()
            .expect("the backup points have been read")
            .as_ref()
            .expect("the backup points are listed");
        listed
            .iter()
            .map(|point| (point.id.clone(), point.key_status_label()))
            .collect()
    })
}

fn backup_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.backup_note())
}

fn automatic_backups_off() -> Config {
    Config {
        backup: BackupConfig {
            enabled: false,
            ..BackupConfig::default()
        },
        ..Config::default()
    }
}

#[gpui::test]
async fn data_and_security_lists_a_plaintext_directorys_points_newest_first_as_unencrypted(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let dir = adamantine_config::data_dir();
    for _ in 0..2 {
        back_up_now(&dir, None, &BackupConfig::default()).expect("a point is taken");
    }
    let (view, mut visual) = open_visual_app_with(cx, startup);

    open_settings_at(&mut visual, Section::DataSecurity);

    let expected: Vec<(String, String)> = indexed_points_newest_first()
        .into_iter()
        .map(|id| (id, "Unencrypted".to_owned()))
        .collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(listed_points(&view, &visual), expected);
    assert!(rendered(&mut visual, "settings-heading-Backups").is_some());
    assert!(rendered(&mut visual, leak(backup_point_selector(&expected[0].0))).is_some());
}

#[gpui::test]
async fn back_up_now_takes_a_point_with_automatic_backups_off_and_lists_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    adamantine_config::save(&automatic_backups_off()).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, saved_config(), plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(listed_points(&view, &visual), []);

    click(&mut visual, BACK_UP_NOW_SELECTOR);

    let on_disk = indexed_points_newest_first();
    assert_eq!(on_disk.len(), 1);
    assert_eq!(
        listed_points(&view, &visual),
        [(on_disk[0].clone(), "Unencrypted".to_owned())]
    );
    assert_eq!(backup_note(&view, &visual), None);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn a_failed_back_up_now_is_reported_in_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    // A file where the backups directory belongs cannot hold backup points.
    std::fs::write(
        adamantine_config::data_dir().join("backups"),
        b"not a directory",
    )
    .expect("the blocking file is written");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, BACK_UP_NOW_SELECTOR);

    let note = backup_note(&view, &visual).expect("the failure is shown");
    assert!(note.starts_with("The backup failed: "), "{note}");
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn back_up_now_with_an_unreadable_config_reports_it_and_ends_the_operation(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is written");

    click(&mut visual, BACK_UP_NOW_SELECTOR);

    let note = backup_note(&view, &visual).expect("the failure is shown");
    assert!(note.contains("config.toml"), "{note}");
    assert!(!adamantine_config::data_dir().join("backups").exists());
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn back_up_now_waits_while_another_data_operation_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, BACK_UP_NOW_SELECTOR);

    assert_eq!(
        backup_note(&view, &visual).as_deref(),
        Some("Wait for the index rebuild to finish.")
    );
    assert!(!adamantine_config::data_dir().join("backups").exists());
    let read =
        settings_modal(&view, &visual).read_with(&visual, |s, _| s.backup_points().is_some());
    assert!(
        !read,
        "the index is not opened while another data operation runs"
    );
    drop(rebuilding);
}

#[gpui::test]
async fn back_up_now_is_switched_off_while_another_data_operation_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    // The search leaves the Back up now row alone.
    let stops_around_back_up_now = |visual: &mut VisualTestContext| {
        open_settings(visual);
        type_text(visual, "back up now");
        let stops = tab_stop_count(visual);
        keys(visual, "escape");
        stops
    };
    let idle = stops_around_back_up_now(&mut visual);
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");

    // A switched-off button is not a Tab stop.
    assert_eq!(stops_around_back_up_now(&mut visual), idle - 1);
    drop(rebuilding);
}

/// Starts Back up now without running the executor, which leaves the backup waiting on the
/// background queue until something does.
fn start_back_up_now(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let modal = settings_modal(view, visual);
    visual.update(|_, cx| modal.update(cx, |_, cx| cx.emit(SettingsEvent::BackUpNow)));
}

#[gpui::test]
async fn back_up_now_says_it_is_taking_a_backup_while_it_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);

    start_back_up_now(&view, &mut visual);

    assert_eq!(
        backup_note(&view, &visual).as_deref(),
        Some("Taking a backup\u{2026}")
    );
    visual.run_until_parked();
    assert_eq!(backup_note(&view, &visual), None);
    assert_eq!(indexed_points_newest_first().len(), 1);
}

#[gpui::test]
async fn a_back_up_now_that_ends_after_settings_closed_is_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(*shown.borrow(), []);

    start_back_up_now(&view, &mut visual);
    // Escape reaches Settings before the executor takes the backup.
    keys(&mut visual, "escape");

    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "A backup point was taken.");
    assert_eq!(indexed_points_newest_first().len(), 1);
}

#[gpui::test]
async fn closing_while_a_data_operation_runs_waits_for_it_and_then_takes_the_backup(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let index = adamantine_config::data_dir()
        .join("backups")
        .join("index.json");
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");

    assert!(!visual.simulate_close(), "the window waits for the backup");
    visual.run_until_parked();
    assert!(!index.exists(), "no backup while the other operation runs");
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::RebuildIndex)
    );

    drop(rebuilding);
    wait_until(&mut visual, |_| index.exists());
    assert_eq!(indexed_points_newest_first().len(), 1);
}

#[gpui::test]
async fn a_second_launch_while_close_waits_for_a_backup_is_offered_retry(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let running = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::Backup)
        })
        .expect("the backup slot is free");

    assert!(
        !visual.simulate_close(),
        "close waits for the data operation"
    );
    let target = Target::explicit(data_dir.path());
    assert!(matches!(
        adamantine_gui::single_instance::request_focus(data_dir.path()),
        Err(adamantine_gui::single_instance::FocusError::Refused { .. })
    ));
    let Startup::Failed(failure) = launch::acquire(&target) else {
        panic!("the second launch did not report the held lock");
    };
    assert_eq!(failure.retry, Some(target));

    drop(running);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

/// Long enough for the hourly backup to come due, with a tick to spare.
const AN_HOUR_AND_A_TICK: Duration = Duration::from_secs(61 * 60);

fn advance_clock(visual: &mut VisualTestContext, duration: Duration) {
    visual.executor().advance_clock(duration);
    visual.run_until_parked();
}

fn change_the_database(view: &Entity<AppView>, visual: &VisualTestContext) {
    view.read_with(visual, |view, _| {
        view.database()
            .expect("the database is open")
            .insert_persona(
                "alice",
                &adamantine_core::persona::PersonaFile {
                    name: "Alice".to_owned(),
                    persona: "curious".to_owned(),
                },
            )
            .expect("a persona is stored");
    });
}

#[gpui::test]
async fn the_hourly_backup_takes_a_point_only_when_the_database_changed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let backups = adamantine_config::data_dir().join("backups");

    advance_clock(&mut visual, Duration::from_secs(59 * 60));
    assert!(!backups.exists(), "no backup within the first hour");

    advance_clock(&mut visual, Duration::from_secs(2 * 60));
    assert_eq!(indexed_points_newest_first().len(), 1);

    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);
    assert_eq!(
        indexed_points_newest_first().len(),
        1,
        "an unchanged database gets no new point"
    );

    change_the_database(&view, &visual);
    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);
    assert_eq!(indexed_points_newest_first().len(), 2);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn a_due_hourly_backup_waits_out_a_data_operation_and_runs_on_the_next_tick(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let backups = adamantine_config::data_dir().join("backups");
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");

    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);
    assert!(
        !backups.exists(),
        "no backup while the other operation runs"
    );

    drop(rebuilding);
    // 61 minutes have passed, so the next tick is a whole minute away.
    advance_clock(&mut visual, Duration::from_secs(59));
    assert!(!backups.exists(), "no tick comes sooner than a minute");
    advance_clock(&mut visual, Duration::from_secs(1));
    assert_eq!(indexed_points_newest_first().len(), 1);
}

#[gpui::test]
async fn with_automatic_backups_off_no_hourly_backup_is_taken(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    adamantine_config::save(&automatic_backups_off()).expect("config is saved");
    let (_view, mut visual) = open_visual_app_with_config(cx, saved_config(), plaintext_startup());

    advance_clock(&mut visual, 3 * AN_HOUR_AND_A_TICK);

    assert!(!adamantine_config::data_dir().join("backups").exists());
}

#[gpui::test]
async fn a_failed_hourly_backup_is_a_failure_toast_with_details(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    // A file where the backups directory belongs makes the backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("file is written");

    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);

    assert_toast_text(&feedback, "The hourly backup failed");
    assert_eq!(toast_count(&mut visual), 1);
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&feedback, "The hourly backup failed", &["backups"]);
}

fn rekey_journal_path() -> PathBuf {
    adamantine_backup::rekey::journal_path(&adamantine_config::data_dir().join("backups"))
}

fn pre_rekey_sidecar_path() -> PathBuf {
    adamantine_backup::rekey::sidecar_path(&adamantine_config::data_dir().join("backups"))
}

/// An encrypted directory holding one point under [`PASSKEY`] and a passkey change to
/// [`NEW_PASSKEY`] interrupted after it wrote its journal, before the database was rekeyed:
/// unlocking with [`PASSKEY`] rolls it back.
fn interrupted_passkey_change_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let new_keys = derived_keys(NEW_PASSKEY);
    adamantine_backup::rekey::prepare_rekey(&dir, &keys, &new_keys).expect("the change begins");
    launch::acquire(&Target::explicit(&dir))
}

/// As [`interrupted_passkey_change_startup`], with a journal that names two other passkeys, so
/// it matches neither the passkey that unlocks nor the one before it.
fn unresolvable_passkey_change_startup() -> Startup {
    let startup = interrupted_passkey_change_startup();
    let fingerprint = |text: &str| {
        adamantine_backup::crypto::compute_kek_fingerprint(derived_keys(text).backup_key())
    };
    adamantine_backup::rekey::write_journal(
        &adamantine_config::data_dir().join("backups"),
        &adamantine_backup::rekey::RekeyJournal {
            old_fp: fingerprint(ARCHIVED_PASSKEY),
            new_fp: fingerprint(NEW_PASSKEY),
        },
    )
    .expect("the journal is rewritten");
    startup
}

/// The keys `text` derives with the isolated data directory's salt.
fn derived_keys(text: &str) -> adamantine_core::crypto::KeySet {
    let salt = read_salt(&adamantine_config::data_dir()).expect("the salt reads");
    adamantine_core::crypto::derive_key_set(passkey(text), &salt).expect("the keys derive")
}

#[gpui::test]
async fn an_interrupted_passkey_change_is_resolved_right_after_unlock(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = interrupted_passkey_change_startup();
    let before_the_change =
        std::fs::read(pre_rekey_sidecar_path()).expect("the index from before the change reads");
    assert!(rekey_journal_path().exists());
    let (view, mut visual) = open_visual_app_with(cx, startup);

    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    wait_until(&mut visual, |_| !rekey_journal_path().exists());

    assert!(!pre_rekey_sidecar_path().exists());
    assert_eq!(backup_index_bytes(), before_the_change);
    assert_eq!(*feedback.borrow(), []);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn a_passkey_change_interrupted_after_the_rekey_is_finished_right_after_unlock(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    let mut database = database.database;
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let new_keys = derived_keys(NEW_PASSKEY);
    adamantine_backup::rekey::prepare_rekey(&dir, &keys, &new_keys).expect("the change begins");
    database
        .rekey(keys.db_key(), new_keys.db_key())
        .expect("the database is rekeyed");
    drop(database);
    let after_the_change = backup_index_bytes();
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    unlock_with_typed_passkey(&view, &mut visual, NEW_PASSKEY);
    wait_until(&mut visual, |_| !rekey_journal_path().exists());

    assert!(!pre_rekey_sidecar_path().exists());
    assert_eq!(
        backup_index_bytes(),
        after_the_change,
        "the index keeps the new passkey"
    );
    assert_eq!(*feedback.borrow(), []);
}

const BACKUP_INDEX_UNAVAILABLE_TOAST: &str = "Backups are paused: an interrupted passkey change \
     left the backup index unable to open. Data & security has the steps to fix it.";

const BACKUP_ACTION_ROWS: [Row; 4] = [
    Row::BackUpNow,
    Row::Verify,
    Row::RebuildIndex,
    Row::ReplaceDatabase,
];

/// Unlocks a directory whose interrupted passkey change matches neither passkey and waits for
/// the toast that says so.
fn unlock_with_an_unresolvable_passkey_change(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext) {
    let startup = unresolvable_passkey_change_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    (view, visual)
}

/// Scrolls the rows of Settings until `selector` is inside the dialog, then clicks it.
fn click_in_settings(visual: &mut VisualTestContext, selector: &'static str) {
    let dialog = rendered(visual, SETTINGS_SELECTOR).expect("Settings is open");
    let rows = point(dialog.right() - px(40.), dialog.center().y);
    for _ in 0..WAIT_STEPS {
        let control = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is drawn"));
        if control.bottom() <= dialog.bottom() {
            return click(visual, selector);
        }
        visual.simulate_event(ScrollEvent {
            position: rows,
            delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    }
    panic!("{selector} cannot be scrolled into Settings");
}

fn backup_actions_locked(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<Option<String>> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        BACKUP_ACTION_ROWS
            .map(|row| settings.locked_reason(row))
            .to_vec()
    })
}

#[gpui::test]
async fn a_passkey_change_matching_neither_passkey_is_a_sticky_toast_opening_the_recovery_steps(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_an_unresolvable_passkey_change(cx);

    assert_toast_text(&feedback, BACKUP_INDEX_UNAVAILABLE_TOAST);
    advance_feedback_clock(&visual, Duration::from_secs(30));
    assert_eq!(
        toast_count(&mut visual),
        1,
        "the toast stays until dismissed"
    );
    assert!(
        rekey_journal_path().exists(),
        "the journal is left as it was"
    );

    click(&mut visual, BACKUP_INDEX_SETTINGS_SELECTOR);

    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    assert_eq!(
        backup_actions_locked(&view, &visual),
        vec![Some(INDEX_UNAVAILABLE_NOTE.to_owned()); BACKUP_ACTION_ROWS.len()]
    );
    let steps = settings_modal(&view, &visual)
        .read_with(&visual, |settings, _| settings.backup_points_status())
        .expect("the steps are shown in place of the points");
    let rename = format!(
        "1. Rename '{}' over '{}'",
        pre_rekey_sidecar_path().display(),
        backup_index_path().display()
    );
    let delete = format!("2. Delete '{}'", rekey_journal_path().display());
    assert!(steps.contains(&rename), "{steps}");
    assert!(steps.contains(&delete), "{steps}");

    // The toast covers part of Settings, so it goes before the actions are clicked. None of
    // them would leave a data operation running that refuses the ones after it.
    visual.update(|window, cx| window.clear_notifications(cx));
    visual.run_until_parked();
    let index = backup_index_bytes();
    for selector in [
        REBUILD_INDEX_SELECTOR,
        REPLACE_DATABASE_SELECTOR,
        BACK_UP_NOW_SELECTOR,
        VERIFY_SELECTOR,
    ] {
        click_in_settings(&mut visual, selector);
    }
    assert!(!visual.did_prompt_for_paths(), "no file dialog opens");
    assert_eq!(backup_note(&view, &visual), None);
    assert_eq!(rebuild_result(&view, &visual), None);
    assert_eq!(verify_result(&view, &visual), None);
    assert_eq!(backup_index_bytes(), index, "no action touched the index");
    assert!(rekey_journal_path().exists());

    std::fs::rename(pre_rekey_sidecar_path(), backup_index_path()).expect("step 1 is done");
    std::fs::remove_file(rekey_journal_path()).expect("step 2 is done");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    open_settings_at(&mut visual, Section::DataSecurity);

    assert_eq!(
        backup_actions_locked(&view, &visual),
        [None, None, None, None]
    );
    assert_eq!(listed_points(&view, &visual).len(), 1);
    assert_eq!(
        *feedback.borrow(),
        [FeedbackText::Toast(BACKUP_INDEX_UNAVAILABLE_TOAST.into())],
        "the toast is raised once and nothing else is reported"
    );
}

#[gpui::test]
async fn while_the_backup_index_cannot_open_change_passkey_is_locked_and_the_toast_goes_once_it_opens(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_an_unresolvable_passkey_change(cx);

    submit(&mut visual, "/passkey");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some(INDEX_UNAVAILABLE_NOTE)
    );
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    open_settings_at(&mut visual, Section::DataSecurity);
    let passkey_locked = settings_modal(&view, &visual)
        .read_with(&visual, |settings, _| settings.locked_reason(Row::Passkey));
    assert_eq!(passkey_locked.as_deref(), Some(INDEX_UNAVAILABLE_NOTE));
    let steps = settings_modal(&view, &visual)
        .read_with(&visual, |settings, _| settings.backup_points_status())
        .expect("the steps are shown in place of the points");
    assert!(
        steps.ends_with("Then close and reopen Settings."),
        "{steps}"
    );
    assert_eq!(toast_count(&mut visual), 1);

    std::fs::rename(pre_rekey_sidecar_path(), backup_index_path()).expect("step 1 is done");
    std::fs::remove_file(rekey_journal_path()).expect("step 2 is done");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_points(&view, visual).len() == 1
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_eq!(toast_count(&mut visual), 0, "the toast is withdrawn");
    let passkey_locked = settings_modal(&view, &visual)
        .read_with(&visual, |settings, _| settings.locked_reason(Row::Passkey));
    assert_eq!(passkey_locked, None);
}

#[gpui::test]
async fn while_the_backup_index_cannot_open_the_hourly_and_closing_backups_are_skipped(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_an_unresolvable_passkey_change(cx);
    let index = backup_index_bytes();
    change_the_database(&view, &visual);

    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);

    assert_eq!(toast_count(&mut visual), 1);
    assert!(!visual.simulate_close(), "the close request waits its turn");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        *feedback.borrow(),
        [FeedbackText::Toast(BACKUP_INDEX_UNAVAILABLE_TOAST.into())],
        "neither backup ran to fail on the index"
    );
    assert_eq!(backup_index_bytes(), index);
    assert!(rekey_journal_path().exists());
}

/// Interrupts a passkey change from [`PASSKEY`] in the open directory with a journal that matches
/// neither passkey, as [`unresolvable_passkey_change_startup`] leaves one before launch.
fn strand_a_passkey_change() {
    let dir = adamantine_config::data_dir();
    adamantine_backup::rekey::prepare_rekey(
        &dir,
        &derived_keys(PASSKEY),
        &derived_keys(NEW_PASSKEY),
    )
    .expect("the change begins");
    let fingerprint = |text: &str| {
        adamantine_backup::crypto::compute_kek_fingerprint(derived_keys(text).backup_key())
    };
    adamantine_backup::rekey::write_journal(
        &dir.join("backups"),
        &adamantine_backup::rekey::RekeyJournal {
            old_fp: fingerprint(ARCHIVED_PASSKEY),
            new_fp: fingerprint(NEW_PASSKEY),
        },
    )
    .expect("the journal is rewritten");
}

/// Unlocks a directory whose interrupted passkey change the unlock resolves, so the backup
/// index opens.
fn unlock_with_a_backup_index_that_opens(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual) = open_visual_app_with(cx, interrupted_passkey_change_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    wait_until(&mut visual, |_| !rekey_journal_path().exists());
    (view, visual)
}

fn backup_points_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual)
        .read_with(visual, |settings, _| settings.backup_points_status())
        .map(|status| status.to_string())
}

#[gpui::test]
async fn a_settings_read_that_newly_finds_the_backup_index_unable_to_open_raises_the_toast(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_a_backup_index_that_opens(cx);
    strand_a_passkey_change();

    open_settings_at(&mut visual, Section::DataSecurity);

    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    assert_toast_text(&feedback, BACKUP_INDEX_UNAVAILABLE_TOAST);
    let steps = backup_points_status(&view, &visual).expect("the steps are shown");
    assert!(
        steps.ends_with("Then close and reopen Settings."),
        "{steps}"
    );
}

#[gpui::test]
async fn a_backup_index_that_then_fails_for_another_reason_shows_that_failure_and_drops_the_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_an_unresolvable_passkey_change(cx);
    std::fs::remove_file(rekey_journal_path()).expect("the journal is removed");
    std::fs::write(backup_index_path(), "not an index").expect("the index is damaged");

    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        backup_points_status(&view, visual)
            .is_some_and(|status| status.starts_with("The backup points could not be read: "))
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_eq!(toast_count(&mut visual), 0, "the toast is withdrawn");
}

#[gpui::test]
async fn replacing_the_database_while_the_backup_index_cannot_open_says_so_and_raises_the_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_a_backup_index_that_opens(cx);
    let id = adamantine_core::session::generate_session_id();
    let (_copy_dir, copy) = plaintext_copy_with_session(&id, "From the file");
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_points(&view, visual).len() == 1
    });
    strand_a_passkey_change();

    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let error = settings_error(&view, &visual).expect("the failure is shown");
    assert_eq!(
        error,
        "The database was not replaced: the mandatory backup could not run: An interrupted \
         passkey change left a journal that matches neither the current passkey nor the one \
         before it, so the backup index cannot open."
    );
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    assert_eq!(
        backup_actions_locked(&view, &visual),
        vec![Some(INDEX_UNAVAILABLE_NOTE.to_owned()); BACKUP_ACTION_ROWS.len()]
    );
}

#[gpui::test]
async fn an_import_replace_while_the_backup_index_cannot_open_says_so_in_its_status(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_an_unresolvable_passkey_change(cx);
    visual.update(|window, cx| window.clear_notifications(cx));
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    commit_import(&view, &mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some(
            "The backup taken before replacing could not run, so nothing was imported: An \
             interrupted passkey change left a journal that matches neither the current \
             passkey nor the one before it, so the backup index cannot open."
        )
    );
}

/// What the Verify row shows of its last result, once there is one.
fn verify_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.verify_result())
}

/// Waits for the check that runs to end and returns what the Verify row shows of it.
fn wait_for_verify_result(view: &Entity<AppView>, visual: &mut VisualTestContext) -> String {
    wait_until(visual, |visual| verify_result(view, visual).is_some());
    verify_result(view, visual).expect("the result is shown")
}

fn operation_progress(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.operation_progress())
}

/// The path of the file of the backup point at `position` in `index.json`.
fn point_file(position: usize) -> PathBuf {
    let backups = adamantine_config::data_dir().join("backups");
    let index = adamantine_backup::index::load_index(&backups.join("index.json"))
        .expect("the backup index reads");
    backups.join(&index.entries[position].filename)
}

/// How long a held read waits for [`HeldFile::release`] before it is let go regardless, long
/// enough for a loaded machine to reach the release.
#[cfg(unix)]
const HOLD_LIMIT: Duration = Duration::from_secs(60);

/// A file swapped for a FIFO, so what reads it waits until [`HeldFile::release`] writes the
/// file's own bytes into it from another thread, and the reader goes on to find the file
/// intact. A read held longer than its limit, as one on the test's own thread would be, since
/// nothing could then release it, is let go and the test fails as the hold drops. A hold still
/// in place when it drops is released then, so a failing test does not leave the reader
/// blocked. The FIFO can be read once: a test holds a file nothing else reads.
#[cfg(unix)]
struct HeldFile {
    path: PathBuf,
    limit: Duration,
    release: std::sync::mpsc::Sender<()>,
    reader_arrived: Arc<AtomicBool>,
    expired: Arc<AtomicBool>,
}

#[cfg(unix)]
impl HeldFile {
    fn new(path: PathBuf) -> Self {
        Self::with_limit(path, HOLD_LIMIT)
    }

    fn with_limit(path: PathBuf, limit: Duration) -> Self {
        let contents = std::fs::read(&path).expect("the file reads");
        std::fs::remove_file(&path).expect("the file is removed");
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .output()
            .expect("mkfifo runs");
        assert!(made.status.success(), "{made:?}");
        let (release, released) = std::sync::mpsc::channel();
        let reader_arrived = Arc::new(AtomicBool::new(false));
        let expired = Arc::new(AtomicBool::new(false));
        let (arrived, overran, fifo_path) = (reader_arrived.clone(), expired.clone(), path.clone());
        std::thread::spawn(move || {
            use std::io::Write as _;
            // Opening the writing end waits for a reader.
            let mut fifo = std::fs::OpenOptions::new()
                .write(true)
                .open(fifo_path)
                .expect("the FIFO opens");
            arrived.store(true, Ordering::SeqCst);
            if released.recv_timeout(limit) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                overran.store(true, Ordering::SeqCst);
            }
            fifo.write_all(&contents).expect("the bytes are written");
        });
        Self {
            path,
            limit,
            release,
            reader_arrived,
            expired,
        }
    }

    /// Whether something has begun to read the file.
    fn has_reader(&self) -> bool {
        self.reader_arrived.load(Ordering::SeqCst)
    }

    fn release(&mut self) {
        // The writing thread is gone once it has written, so there is nobody left to tell.
        self.release.send(()).ok();
    }
}

#[cfg(unix)]
impl Drop for HeldFile {
    fn drop(&mut self) {
        self.release();
        if self.expired.load(Ordering::SeqCst) && !std::thread::panicking() {
            panic!(
                "the held file {} was not released within {:?}",
                self.path.display(),
                self.limit
            );
        }
    }
}

#[cfg(unix)]
#[test]
#[should_panic(expected = "was not released within")]
fn a_held_file_read_by_the_thread_that_would_release_it_is_let_go_and_fails() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("held");
    std::fs::write(&path, b"contents").expect("the file is written");
    let held = HeldFile::with_limit(path.clone(), Duration::from_millis(50));

    assert_eq!(std::fs::read(&path).expect("the read ends"), b"contents");
    drop(held);
}

const ARCHIVED_PASSKEY: &str = "the passkey before this one";

/// An encrypted directory unlocked with [`PASSKEY`] holding one point under it and, made earlier
/// with the directory's salt as a passkey change leaves it, a chain of a base and a diff under
/// [`ARCHIVED_PASSKEY`]. Returns the ids of the archived base and diff and the current point.
fn open_with_an_archived_chain(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, [String; 3]) {
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a current point");

    let earlier = tempfile::tempdir().expect("temp dir");
    let salt = read_salt(&dir).expect("the salt reads");
    let archived = adamantine_core::crypto::derive_key_set(passkey(ARCHIVED_PASSKEY), &salt)
        .expect("the archived keys derive");
    let connection =
        rusqlite::Connection::open(earlier.path().join("data.db")).expect("database opens");
    connection
        .execute_batch(&archived.db_key().key_pragma())
        .expect("keyed");
    connection
        .execute_batch("CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('archived');")
        .expect("written");
    back_up_now(earlier.path(), Some(&archived), &BackupConfig::default()).expect("a base");
    connection
        .execute_batch("INSERT INTO t VALUES ('more');")
        .expect("written");
    drop(connection);
    back_up_now(earlier.path(), Some(&archived), &BackupConfig::default()).expect("a diff");

    let backups = dir.join("backups");
    let earlier_index =
        adamantine_backup::index::load_index(&earlier.path().join("backups/index.json"))
            .expect("index reads");
    for entry in &earlier_index.entries {
        std::fs::copy(
            earlier.path().join("backups").join(&entry.filename),
            backups.join(&entry.filename),
        )
        .expect("the file is copied");
    }
    let mut index =
        adamantine_backup::index::load_index(&backups.join("index.json")).expect("index reads");
    let current = index.entries[0].id.clone();
    // Ahead of the current point, so a later backup keeps extending the current chain.
    index
        .entries
        .splice(0..0, earlier_index.entries.iter().cloned());
    adamantine_backup::index::save_index(&backups.join("index.json"), &index).expect("index saved");

    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    let ids = [
        earlier_index.entries[0].id.clone(),
        earlier_index.entries[1].id.clone(),
        current,
    ];
    (view, visual, ids)
}

#[gpui::test]
async fn verify_reports_a_clean_check_in_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    for _ in 0..2 {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, VERIFY_SELECTOR);

    assert_eq!(
        wait_for_verify_result(&view, &mut visual),
        "Checked 2 backup points. No errors found."
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
    assert_eq!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR), None);
}

#[gpui::test]
async fn verify_lists_a_damaged_point_in_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    for _ in 0..2 {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
    let damaged = indexed_points_newest_first()[0].clone();
    std::fs::write(point_file(1), b"damaged").expect("the file is damaged");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, VERIFY_SELECTOR);

    let result = wait_for_verify_result(&view, &mut visual);
    let mut lines = result.lines();
    assert_eq!(
        lines.next(),
        Some("Checked 2 backup points. Found 1 error.")
    );
    let error = lines.next().expect("the error is listed");
    assert!(error.contains(&damaged), "{result}");
    assert_eq!(lines.next(), None);
}

#[gpui::test]
async fn a_full_check_replays_the_current_chain_and_reports_the_archived_one_without_asking(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, FULL_CHECK_SELECTOR);
    click(&mut visual, VERIFY_SELECTOR);

    let result = wait_for_verify_result(&view, &mut visual);
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines.len(), 2, "{result}");
    assert_eq!(lines[0], "Checked 3 backup points. No errors found.");
    assert!(lines[1].starts_with("Chain from "), "{result}");
    assert!(lines[1].contains("Archived (key "), "{result}");
    assert!(
        lines[1].ends_with(": Not replayed: needs the passkey it was made with"),
        "{result}"
    );
    assert!(
        view.read_with(&visual, |view, _| view.chain_passkey_dialog().is_none()),
        "a full check asks for no passkey"
    );
}

#[gpui::test]
async fn check_with_its_passkey_replays_one_archived_chain_and_refuses_a_wrong_passkey(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, [base, diff, current]) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    assert!(rendered(&mut visual, leak(check_with_passkey_selector(&base))).is_some());
    assert_eq!(
        rendered(&mut visual, leak(check_with_passkey_selector(&current))),
        None,
        "a current point has nothing to check with a passkey"
    );

    // The row's context menu offers it too, after Restore….
    let row = rendered(&mut visual, leak(backup_point_selector(&diff))).expect("the row is drawn");
    right_click_at(&mut visual, row.center());
    choose_from_menu(&mut visual, 2);
    assert!(view.read_with(&visual, |view, _| view.chain_passkey_dialog().is_some()));
    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.chain_passkey_dialog().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());

    click(&mut visual, leak(check_with_passkey_selector(&diff)));
    let form = view.read_with(&visual, |view, _| {
        view.chain_passkey_dialog()
            .cloned()
            .expect("the passkey is asked for")
    });
    assert!(form.read_with(&visual, |form, cx| form.is_masked(cx)));
    type_into_focus(&mut visual, "not the passkey");
    click(&mut visual, CHAIN_PASSKEY_CHECK_SELECTOR);
    wait_until(&mut visual, |visual| {
        !form.read_with(visual, |form, _| form.is_busy())
    });
    assert_eq!(
        form.read_with(&visual, |form, _| form.error().map(str::to_owned)),
        Some("That passkey does not open this chain.".to_owned())
    );
    assert_eq!(verify_result(&view, &visual), None);

    keys(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    click(&mut visual, CHAIN_PASSKEY_CHECK_SELECTOR);

    assert_eq!(
        wait_for_verify_result(&view, &mut visual),
        "Checked 2 backup points. No errors found."
    );
    assert!(view.read_with(&visual, |view, _| view.chain_passkey_dialog().is_none()));
    let config = std::fs::read_to_string(adamantine_config::config_path()).unwrap_or_default();
    assert!(!config.contains(ARCHIVED_PASSKEY), "{config}");
}

#[cfg(unix)]
#[gpui::test]
async fn verify_shows_its_progress_again_in_a_reopened_settings_and_cancel_stops_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    for _ in 0..2 {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
    let mut held = HeldFile::new(point_file(0));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, VERIFY_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).as_deref() == Some("Checking backup points… 0 of 2")
    });

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(
        operation_progress(&view, &visual).as_deref(),
        Some("Checking backup points… 0 of 2")
    );
    assert_eq!(
        backup_note(&view, &visual).as_deref(),
        Some("Wait for the backup check to finish.")
    );
    click(&mut visual, CANCEL_OPERATION_SELECTOR);
    held.release();

    assert_eq!(
        wait_for_verify_result(&view, &mut visual),
        "Cancelled after checking 1 of 2 backup points. No errors found."
    );
    assert_eq!(operation_progress(&view, &visual), None);
    wait_until(&mut visual, |visual| {
        settings_modal(&view, visual).read_with(visual, |s, _| s.backup_points().is_some())
    });
    assert_eq!(
        listed_points(&view, &visual).len(),
        2,
        "the deferred list is read at the end"
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[cfg(unix)]
#[gpui::test]
async fn closing_settings_leaves_verify_running_behind_a_gear_spinner_and_ends_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    for _ in 0..2 {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
    let mut held = HeldFile::new(point_file(0));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, VERIFY_SELECTOR);

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR).is_some());

    held.release();
    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "The backup check finished");
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &shown,
        "The backup check finished",
        &["Checked 2 backup points. No errors found."],
    );
    keys(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR), None);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[cfg(unix)]
#[gpui::test]
async fn closing_the_window_cancels_a_running_verify_and_takes_the_closing_backup(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    for _ in 0..3 {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
    // The first diff: the closing backup reads only the base, so the FIFO is read once.
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, VERIFY_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).as_deref() == Some("Checking backup points… 1 of 3")
    });
    keys(&mut visual, "escape");

    assert!(!visual.simulate_close(), "the window waits for the backup");
    held.release();

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        indexed_points_newest_first().len(),
        4,
        "the closing backup is taken"
    );
    assert!(
        shown.borrow().contains(&FeedbackText::Toast(
            "The backup check was cancelled".into()
        )),
        "{:?}",
        shown.borrow()
    );
}

/// Starts a check and closes Settings before its outcome can reach the foreground.
fn verify_after_settings_close(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    scope: VerifyScope,
) {
    let modal = settings_modal(view, visual);
    visual.update(|_, cx| modal.update(cx, |_, cx| cx.emit(SettingsEvent::Verify(scope))));
    keys(visual, "escape");
    assert!(view.read_with(visual, |view, _| view.settings_modal().is_none()));
}

#[gpui::test]
async fn a_check_that_finds_errors_after_settings_closed_is_a_failure_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    take_points(2);
    let damaged = indexed_points_newest_first()[0].clone();
    std::fs::write(point_file(1), b"damaged").expect("the file is damaged");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    verify_after_settings_close(&view, &mut visual, VerifyScope::Files);

    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "The backup check found errors");
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(&shown, "The backup check found errors", &[&damaged]);
}

#[gpui::test]
async fn a_check_that_cannot_run_after_settings_closed_is_a_failure_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    take_points(1);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    std::fs::write(backup_index_path(), "not an index").expect("the index is damaged");

    verify_after_settings_close(&view, &mut visual, VerifyScope::Files);

    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "The backup check failed");
}

#[gpui::test]
async fn a_full_check_that_ends_after_settings_closed_tells_what_it_did_not_replay(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, _) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 3);

    verify_after_settings_close(&view, &mut visual, VerifyScope::Full);

    wait_until(&mut visual, |_| {
        shown
            .borrow()
            .contains(&FeedbackText::Toast("The backup check finished".into()))
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &shown,
        "The backup check finished",
        &["Not replayed: needs the passkey it was made with"],
    );
}

#[gpui::test]
async fn closing_while_a_chains_passkey_is_checked_leaves_the_chain_unchecked(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, [_, diff, _]) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 3);
    click(&mut visual, leak(check_with_passkey_selector(&diff)));
    let form = view.read_with(&visual, |view, _| {
        view.chain_passkey_dialog()
            .cloned()
            .expect("the passkey is asked for")
    });
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);

    // The window is asked to close before the derived keys can reach the foreground.
    visual.update(|_, cx| form.update(cx, |_, cx| cx.emit(ChainPasskeyEvent::Submit)));
    assert!(!visual.simulate_close(), "the window waits for the backup");

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        form.read_with(&visual, |form, _| form.error().map(str::to_owned)),
        Some("The window is closing, so the chain was not checked.".to_owned())
    );
    assert!(
        !shown.borrow().iter().any(|text| matches!(
            text,
            FeedbackText::Toast(toast) if toast.starts_with("The backup check")
        )),
        "{:?}",
        shown.borrow()
    );
}

/// What the Rebuild index row shows of its last result, once there is one.
fn rebuild_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.rebuild_result())
}

/// Waits for the rebuild that runs to end and returns what the Rebuild index row shows of it.
fn wait_for_rebuild_result(view: &Entity<AppView>, visual: &mut VisualTestContext) -> String {
    wait_until(visual, |visual| rebuild_result(view, visual).is_some());
    rebuild_result(view, visual).expect("the result is shown")
}

fn backup_index_path() -> PathBuf {
    adamantine_config::data_dir()
        .join("backups")
        .join("index.json")
}

fn backup_index_bytes() -> Vec<u8> {
    std::fs::read(backup_index_path()).expect("the backup index reads")
}

fn pre_rebuild_copy() -> PathBuf {
    adamantine_config::data_dir()
        .join("backups")
        .join(PRE_REBUILD_COPY)
}

fn copied_aside_line() -> String {
    format!(
        "The old index was copied to {}.",
        pre_rebuild_copy().display()
    )
}

fn take_points(count: usize) {
    for _ in 0..count {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
}

fn listed_point_count(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Option<usize> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings
            .backup_points()
            .and_then(|points| points.as_ref().ok())
            .map(Vec::len)
    })
}

#[gpui::test]
async fn rebuild_index_reconstructs_a_lost_index_copies_the_old_one_aside_and_lists_the_points(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let points = indexed_points_newest_first();
    adamantine_backup::index::save_index(
        &backup_index_path(),
        &adamantine_backup::index::BackupIndex::new(),
    )
    .expect("the index is emptied");
    let lost = backup_index_bytes();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(0)
    });

    click(&mut visual, REBUILD_INDEX_SELECTOR);

    assert_eq!(
        wait_for_rebuild_result(&view, &mut visual),
        format!(
            "Rebuilt the index with 2 backup points.\n{}",
            copied_aside_line()
        )
    );
    assert_eq!(
        std::fs::read(pre_rebuild_copy()).expect("the copy reads"),
        lost
    );
    assert_eq!(indexed_points_newest_first(), points);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(2)
    });
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
    assert_eq!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR), None);
}

#[gpui::test]
async fn rebuild_index_lists_a_file_it_cannot_use_as_a_warning(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let stray = "20200101T000000.000Z-base.bak";
    std::fs::write(
        adamantine_config::data_dir().join("backups").join(stray),
        b"not a backup",
    )
    .expect("a stray file is written");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REBUILD_INDEX_SELECTOR);

    let result = wait_for_rebuild_result(&view, &mut visual);
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines.len(), 3, "{result}");
    assert_eq!(
        lines[0],
        "Rebuilt the index with 2 backup points. 1 file could not be used."
    );
    assert_eq!(lines[1], copied_aside_line());
    assert!(lines[2].contains(stray), "{result}");
    assert_eq!(indexed_points_newest_first().len(), 2);
}

fn smaller_rebuild_question() -> FeedbackText {
    FeedbackText::Question {
        title: "Replace the backup index",
        body: "The rebuild found fewer backup points than the index lists: 2 instead of 3. \
               Replacing the index drops the others from the backup point list; the old index \
               stays copied aside."
            .into(),
    }
}

#[gpui::test]
async fn a_smaller_rebuild_asks_first_and_cancel_keeps_the_old_index(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    take_points(3);
    std::fs::remove_file(point_file(2)).expect("a point's file is removed");
    let old = backup_index_bytes();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    assert_eq!(shown.borrow().last(), Some(&smaller_rebuild_question()));
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::RebuildIndex),
        "nothing changes the index while the question is open"
    );
    assert_eq!(
        backup_index_bytes(),
        old,
        "nothing is saved before confirming"
    );
    activate_focused(&mut visual);

    assert_eq!(
        rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
        None,
        "Cancel has the focus"
    );
    assert_eq!(
        wait_for_rebuild_result(&view, &mut visual),
        "Kept the old index of 3 backup points; the rebuild found 2."
    );
    assert_eq!(backup_index_bytes(), old);
    assert!(
        !pre_rebuild_copy().exists(),
        "only a save copies the index aside"
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(3)
    });
}

#[gpui::test]
async fn escape_on_a_smaller_rebuilds_question_keeps_the_old_index(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(3);
    std::fs::remove_file(point_file(2)).expect("a point's file is removed");
    let old = backup_index_bytes();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    keys(&mut visual, "escape");

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert_eq!(
        wait_for_rebuild_result(&view, &mut visual),
        "Kept the old index of 3 backup points; the rebuild found 2."
    );
    assert_eq!(backup_index_bytes(), old);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn a_smaller_rebuild_is_saved_once_confirmed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(3);
    std::fs::remove_file(point_file(2)).expect("a point's file is removed");
    let old = backup_index_bytes();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(3)
    });

    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(
        wait_for_rebuild_result(&view, &mut visual),
        format!(
            "Rebuilt the index with 2 backup points.\n{}",
            copied_aside_line()
        )
    );
    assert_eq!(indexed_points_newest_first().len(), 2);
    assert_eq!(
        std::fs::read(pre_rebuild_copy()).expect("the copy reads"),
        old
    );
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(2)
    });
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[cfg(unix)]
#[gpui::test]
async fn cancelling_a_rebuild_saves_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let old = backup_index_bytes();
    // The diff, the newest point, so the rebuild takes it last.
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).as_deref() == Some("Rebuilding the index… 1 of 2")
    });
    assert_eq!(
        backup_note(&view, &visual).as_deref(),
        Some("Wait for the index rebuild to finish.")
    );

    click(&mut visual, CANCEL_OPERATION_SELECTOR);
    held.release();

    assert_eq!(
        wait_for_rebuild_result(&view, &mut visual),
        "Rebuild index was cancelled. The index was not changed."
    );
    assert_eq!(backup_index_bytes(), old);
    assert!(
        !pre_rebuild_copy().exists(),
        "only a save copies the index aside"
    );
    assert_eq!(operation_progress(&view, &visual), None);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[cfg(unix)]
#[gpui::test]
async fn closing_settings_leaves_a_rebuild_running_behind_a_gear_spinner_and_ends_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    take_points(2);
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR).is_some());

    held.release();
    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "The backup index was rebuilt");
    // Settings leaves over its exit transition, which runs on the test clock.
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &shown,
        "The backup index was rebuilt",
        &[
            "Rebuilt the index with 2 backup points.",
            &copied_aside_line(),
        ],
    );
    assert_eq!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR), None);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[cfg(unix)]
#[gpui::test]
async fn closing_the_window_cancels_a_running_rebuild_and_takes_the_closing_backup(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    take_points(2);
    // The diff: the closing backup reads only the base, so the FIFO is read once.
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).as_deref() == Some("Rebuilding the index… 1 of 2")
    });
    keys(&mut visual, "escape");

    assert!(!visual.simulate_close(), "the window waits for the backup");
    held.release();

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        indexed_points_newest_first().len(),
        3,
        "the old index is kept and the closing backup is taken"
    );
    assert!(
        shown.borrow().contains(&FeedbackText::Toast(
            "Rebuild index was cancelled. The index was not changed.".into()
        )),
        "{:?}",
        shown.borrow()
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_closing_backup_that_fails_with_settings_open_settles_its_point_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).as_deref() == Some("Rebuilding the index… 1 of 2")
    });
    keys(&mut visual, "escape");
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(
        backup_points_status(&view, &visual).as_deref(),
        Some("Reading the backup points…"),
        "the read waits for the rebuild"
    );
    // A damaged index makes the closing backup fail.
    std::fs::write(backup_index_path(), "not an index").expect("the index is damaged");

    assert!(!visual.simulate_close(), "the window waits for the backup");
    held.release();

    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    wait_until(&mut visual, |visual| {
        backup_points_status(&view, visual)
            .is_some_and(|status| status.starts_with("The backup points could not be read: "))
    });
}

#[gpui::test]
async fn closing_the_window_while_a_smaller_rebuild_asks_keeps_the_old_index(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(3);
    std::fs::remove_file(point_file(2)).expect("a point's file is removed");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    assert!(!visual.simulate_close(), "the window waits for the backup");

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        indexed_points_newest_first().len(),
        4,
        "the old index is kept and the closing backup is taken"
    );
    drop(view);
}

#[cfg(unix)]
#[gpui::test]
async fn a_row_operation_that_ends_late_leaves_a_newer_one_shown(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(1);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    let modal = settings_modal(&view, &visual);
    let verify = |visual: &mut VisualTestContext| {
        visual.update(|_, cx| {
            modal.update(cx, |_, cx| {
                cx.emit(SettingsEvent::Verify(VerifyScope::Files))
            });
        });
    };

    verify(&mut visual);
    // The first check's worker ends and gives the operation back; its end is not handled on
    // the foreground until the executor runs again.
    for _ in 0..WAIT_STEPS {
        if view
            .read_with(&visual, |view, _| view.data_operations().running())
            .is_none()
        {
            break;
        }
        std::thread::sleep(WAIT_STEP);
    }
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
    let mut held = HeldFile::new(point_file(0));
    verify(&mut visual);
    visual.run_until_parked();

    assert_eq!(
        operation_progress(&view, &visual).as_deref(),
        Some("Checking backup points… 0 of 1"),
        "the first check's end leaves the second one shown"
    );
    assert!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR).is_some());
    held.release();
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).is_none()
    });
}

#[gpui::test]
async fn the_backup_switch_and_a_retention_number_are_saved_to_config(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    type_text(&mut visual, "keep all");
    assert!(row_shown(
        &mut visual,
        Row::Retention(RetentionNumber::KeepAllDays)
    ));

    type_into(
        &mut visual,
        retention_selector(RetentionNumber::KeepAllDays),
        "3",
    );
    assert_eq!(saved_config().backup.keep_all_days, 3);

    type_into(
        &mut visual,
        retention_selector(RetentionNumber::KeepAllDays),
        "three",
    );
    let error = settings_modal(&view, &visual)
        .read_with(&visual, |s, _| s.error().map(str::to_owned))
        .expect("the refusal is shown");
    assert!(error.contains("backup.keep_all_days"), "{error}");
    assert_eq!(saved_config().backup.keep_all_days, 3);

    keys(&mut visual, filter_shortcut());
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "automatic");
    click(&mut visual, BACKUPS_ENABLED_SELECTOR);
    assert!(!saved_config().backup.enabled);
    assert_eq!(saved_config().backup.keep_all_days, 3);
}

#[gpui::test]
async fn back_up_now_and_a_retention_number_work_from_the_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    type_text(&mut visual, "back up now");
    // From the search field: the rail, the Close button, then Back up now.
    keys(&mut visual, "tab tab tab");
    activate_focused(&mut visual);
    assert_eq!(indexed_points_newest_first().len(), 1);

    keys(&mut visual, "shift-tab shift-tab shift-tab");
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "rebase ceiling");
    keys(&mut visual, "tab tab tab");
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "4");
    keys(&mut visual, "enter");
    assert_eq!(saved_config().backup.rebase_hard_ceiling, 4);
}

#[gpui::test]
async fn a_remembered_device_toast_replaces_an_open_library_with_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    submit(&mut visual, "/library");
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert_eq!(rendered(&mut visual, LIBRARY_SELECTOR), None);
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    submit(&mut visual, "/library");
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
}

#[gpui::test]
async fn forgetting_without_a_credential_store_says_there_is_nothing_to_forget(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (window, _) = open_app(cx, Config::default());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();

    visual.dispatch_action(ForgetThisDevice);
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_toast_text(&feedback, "Nothing to forget");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&feedback, "Nothing to forget", &["credential store"]);
}

#[gpui::test]
async fn forgetting_without_a_credential_store_turns_remembering_off_for_good(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    adamantine_config::save(&remembering_config()).expect("config is saved");
    let (window, view) = open_app_with(cx, saved_config(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    click(&mut visual, FORGET_DEVICE_SELECTOR);

    assert!(!saved_config().unlock.remember_device);
    assert_eq!(rendered(&mut visual, FORGET_DEVICE_SELECTOR), None);
    assert_toast_text(
        &feedback,
        "This device is no longer remembered. This app has no credential store, so an entry \
         saved earlier could not be deleted.",
    );
    close_app(window, view, visual, cx);

    let startup = launch::acquire(&Target::explicit(adamantine_config::data_dir()));
    let (window, view) = open_app_with(cx, saved_config(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        rendered(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR),
        None
    );
}

/// An askpass program that waits for `release` to exist, then runs the shell `after`.
#[cfg(unix)]
fn hung_askpass(after: &str) -> (PathBuf, PathBuf, TempDir) {
    let tools = tempfile::tempdir().expect("askpass dir");
    let release = tools.path().join("release");
    let program = askpass_script(
        tools.path(),
        &format!(
            "while [ ! -e '{}' ]; do sleep 0.02; done\n{after}",
            release.display()
        ),
    );
    (program, release, tools)
}

#[cfg(unix)]
async fn type_instead_of_a_hung_askpass(late_result: &str, cx: &mut TestAppContext) {
    // The askpass program finishes on the tokio runtime, so the executor must expect a wake from
    // another thread before it happens.
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (program, release, _tools) = hung_askpass(late_result);
    let (_window, view) = open_app_with_askpass(
        cx,
        Config::default(),
        encrypted_dir_startup(),
        Some(program),
    );
    let mut visual = VisualTestContext::from_window(_window.into(), cx);
    visual.run_until_parked();
    assert!(view.read_with(&visual, |view, cx| view.is_busy(cx)));

    click(&mut visual, TYPE_PASSKEY_SELECTOR);

    assert!(is_idle(&view, &mut visual));
    assert_eq!(rendered(&mut visual, TYPE_PASSKEY_SELECTOR), None);
    let screen = unlock_screen(&view, &visual);
    let focus = screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx));
    assert!(visual.update(|window, _| focus.is_focused(window)));

    std::fs::write(&release, "").expect("the askpass program is released");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.dropped_unlock_results()) == 1
    });
    assert!(is_idle(&view, &mut visual));
    assert_eq!(
        unlock_error(&view, &visual),
        None,
        "the late result is ignored"
    );
    assert!(!showing_layout(&view, &visual));

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
}

#[cfg(unix)]
#[gpui::test]
async fn the_user_can_type_instead_of_waiting_for_a_hung_askpass_and_its_late_failure_is_ignored(
    cx: &mut TestAppContext,
) {
    type_instead_of_a_hung_askpass("echo 'too late' >&2\nexit 1", cx).await;
}

#[cfg(unix)]
#[gpui::test]
async fn a_hung_askpass_that_answers_after_the_user_typed_instead_does_not_unlock_behind_them(
    cx: &mut TestAppContext,
) {
    type_instead_of_a_hung_askpass(&format!("echo '{PASSKEY}'"), cx).await;
}

#[cfg(unix)]
#[gpui::test]
async fn a_stale_entry_is_reported_in_the_layout_when_askpass_unlocks_anyway(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let tools = tempfile::tempdir().expect("askpass dir");
    let program = askpass_script(tools.path(), &format!("echo '{PASSKEY}'"));
    let store = in_memory_store();
    let startup = encrypted_dir_startup();
    store
        .set(&remembered_account(), &[2])
        .expect("the entry is written");
    let (_window, view, mut visual) =
        open_with_config(cx, remembering_config(), startup, &store, Some(program));

    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_toast_mentions(
        &feedback,
        &["Remembered device not used: ", "unknown format version (2)"],
    );
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

/// Opens the app on `startup` with the saved settings pointing at `api_url`, which is where the
/// chat takes its connection from.
fn open_chatting(
    cx: &mut TestAppContext,
    api_url: &str,
    startup: Startup,
) -> (Entity<AppView>, VisualTestContext) {
    open_chatting_configured(cx, Config::default(), api_url, startup)
}

/// Starts the app with `config` pointed at `api_url`, saved and launched with as `main` does.
fn open_chatting_configured(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    startup: Startup,
) -> (Entity<AppView>, VisualTestContext) {
    let config = Config {
        api_url: Some(api_url.to_owned()),
        ..config
    };
    adamantine_config::save(&config).expect("config is saved");
    open_visual_app_with_config(cx, config, startup)
}

/// Opens the app on a stored session holding `messages`, a branch in the order given.
fn open_chat(
    cx: &mut TestAppContext,
    api_url: &str,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    open_chat_configured(cx, Config::default(), api_url, messages)
}

/// [`open_chat`] launched with `config`.
fn open_chat_configured(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let mut session = adamantine_core::session::Session::default();
    let mut parent = None;
    for (role, text) in messages {
        let message = adamantine_core::session::Message::new(*role, (*text).to_owned());
        parent = Some(session.tree.push(parent, message));
    }
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session).expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, visual) = open_chatting_configured(cx, config, api_url, startup);
    (view, visual, id)
}

fn stored_messages(id: &str) -> Vec<(Role, String)> {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    sessions_store::open_session(&db, id)
        .expect("session opens")
        .tree
        .nodes()
        .iter()
        .map(|node| (node.message.role, node.message.content.clone()))
        .collect()
}

fn shown_messages(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<(Role, String)> {
    view.read_with(visual, |view, cx| {
        view.chat()
            .read(cx)
            .messages()
            .iter()
            .map(|message| (message.role, message.text.clone()))
            .collect()
    })
}

fn chat_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&ChatView, &gpui::App) -> T,
) -> T {
    view.read_with(visual, |view, cx| read(view.chat().read(cx), cx))
}

fn draft(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.draft().map(str::to_owned))
}

fn is_generating(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_generating())
}

fn chat_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.error().map(str::to_owned))
}

fn composer_text(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_value(view, visual, |chat, cx| chat.composer_text(cx))
}

fn focus_composer(visual: &mut VisualTestContext) {
    click(visual, COMPOSER_SELECTOR);
}

/// Presses Enter as a Linux or Windows platform delivers it, which is without a character.
/// `simulate_keystrokes("enter")` has GPUI synthesise the character "\n" and, because a
/// composer set to send on Enter lets the key press go on, insert it into the text. No platform
/// does that: macOS routes an unhandled Return to the keybinding path, not to text insertion.
fn press_enter(visual: &mut VisualTestContext) {
    visual.simulate_event(KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: "enter".to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    });
}

/// Presses Shift+Enter as a platform delivers it, which like Enter is without a character.
fn press_shift_enter(visual: &mut VisualTestContext) {
    visual.simulate_event(KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::shift(),
            key: "enter".to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    });
    visual.run_until_parked();
}

/// Opens a chat on `server` with Send with Enter switched off in the saved config.
fn open_chat_sending_with_shift_enter(
    cx: &mut TestAppContext,
    server: &MockServer,
) -> (Entity<AppView>, VisualTestContext, String) {
    let config = Config {
        composer: ComposerConfig {
            send_with_enter: false,
        },
        ..Config::default()
    };
    open_chat_showing(cx, server, config, &[])
}

fn type_message(visual: &mut VisualTestContext, text: &str) {
    focus_composer(visual);
    visual.simulate_input(text);
    visual.run_until_parked();
}

fn wait_for_draft(view: &Entity<AppView>, visual: &mut VisualTestContext, expected: &str) {
    wait_until(visual, |visual| {
        draft(view, visual).as_deref() == Some(expected)
    });
}

/// Waits for the generation to end and for the sessions to be read again after it.
fn wait_for_idle_chat(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| !is_generating(view, visual));
    settle_stored_work(visual);
}

#[gpui::test]
async fn the_chat_shows_each_message_of_the_branch_with_its_role(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Is anyone there?"),
            (Role::Assistant, "Yes, I am here."),
        ],
    );

    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Is anyone there?".to_owned()),
            (Role::Assistant, "Yes, I am here.".to_owned())
        ]
    );
    let first = rendered(&mut visual, leak(message_selector(0))).expect("first message renders");
    let second = rendered(&mut visual, leak(message_selector(1))).expect("second message renders");
    assert!(first.origin.y < second.origin.y);
    assert!(rendered(&mut visual, COMPOSER_SELECTOR).is_some());
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, STOP_SELECTOR), None);
}

#[gpui::test]
async fn a_streamed_reply_appears_as_it_arrives_and_is_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["Hello"]), phase(&[" wor"]), phase(&["ld"])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Say hello");
    press_enter(&mut visual);
    visual.run_until_parked();

    assert!(is_generating(&view, &visual));
    assert_eq!(
        composer_text(&view, &visual),
        "",
        "sending clears the composer"
    );
    assert!(rendered(&mut visual, STOP_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, SEND_SELECTOR), None);
    wait_for_draft(&view, &mut visual, "Hello");
    assert!(rendered(&mut visual, DRAFT_SELECTOR).is_some());
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Say hello".to_owned())],
        "the sent message is stored before the reply arrives"
    );
    stream.release();
    wait_for_draft(&view, &mut visual, "Hello wor");
    stream.release();
    wait_for_draft(&view, &mut visual, "Hello world");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);

    let expected = [
        (Role::User, "Say hello".to_owned()),
        (Role::Assistant, "Hello world".to_owned()),
    ];
    assert_eq!(stored_messages(&id), expected);
    assert_eq!(shown_messages(&view, &visual), expected);
    assert_eq!(draft(&view, &visual), None);
    assert_eq!(chat_error(&view, &visual), None);
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, STOP_SELECTOR), None);
}

#[gpui::test]
async fn stopping_mid_stream_keeps_the_partial_reply_as_a_branch(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once upon", " a time"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once upon a time");

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    let expected = [
        (Role::User, "Tell a story".to_owned()),
        (Role::Assistant, "Once upon a time".to_owned()),
    ];
    assert_eq!(stored_messages(&id), expected);
    assert_eq!(shown_messages(&view, &visual), expected);
    assert_eq!(chat_error(&view, &visual), None);
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    wait_until(&mut visual, |_| stream.client_left());
}

#[gpui::test]
async fn double_clicking_send_does_not_stop_the_reply_it_started(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Hello"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Say hello");

    double_click(&mut visual, SEND_SELECTOR);
    wait_for_draft(&view, &mut visual, "Hello");

    assert!(is_generating(&view, &visual));
    assert!(rendered(&mut visual, STOP_SELECTOR).is_some());
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn continuing_a_reply_streams_its_extension_and_keeps_the_original_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[" a time"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Tell a story"), (Role::Assistant, "Once upon")],
    );

    submit(&mut visual, "/continue");
    wait_for_draft(&view, &mut visual, "Once upon a time");
    assert_eq!(stored_messages(&id).len(), 2);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "Once upon a time"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3);
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(shown_texts(&view, &visual), ["Tell a story", "Once upon"]);
}

#[gpui::test]
async fn escape_stops_generation(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go on");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");

    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Go on".to_owned()),
            (Role::Assistant, "Partial".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_server_error_is_shown_under_the_messages_with_url_and_status(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("model exploded"),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    type_message(&mut visual, "Will this work?");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("an error is shown");
    assert!(
        error.contains(&format!("{}/v1/completions", server.uri())),
        "the request URL is named: {error}"
    );
    assert!(error.contains("500"), "the status is named: {error}");
    assert!(
        error.contains("model exploded"),
        "the body is quoted: {error}"
    );
    assert!(rendered(&mut visual, CHAT_ERROR_SELECTOR).is_some());
    let message = rendered(&mut visual, leak(message_selector(0))).expect("the message stays");
    let error_bounds = rendered(&mut visual, CHAT_ERROR_SELECTOR).expect("the error renders");
    assert!(
        error_bounds.origin.y > message.origin.y,
        "the error sits under the last message"
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Will this work?".to_owned())],
        "the message stays and no reply is created"
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(!is_generating(&view, &visual));
}

#[gpui::test]
async fn a_failed_send_wraps_its_whole_reason_beside_a_standard_size_retry(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(500)
            .set_body_string(format!("model exploded\n{}", "and said why ".repeat(60))),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    type_message(&mut visual, "Will this work?");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    visual.run_until_parked();

    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let reason = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
    let retry = bounds_of(&mut visual, RETRY_SELECTOR);
    assert_near(
        reason.left() - chat.left(),
        20.,
        "the reason keeps the lane's padding",
    );
    assert!(
        reason.size.height > px(48.),
        "the long reason wraps over several lines: {reason:?}"
    );
    assert_near(
        retry.top() - reason.top(),
        0.,
        "Retry is beside the reason's first line",
    );
    assert!(retry.left() >= reason.right(), "{retry:?} {reason:?}");
    assert!(
        retry.right() <= chat.right() - px(20.),
        "{retry:?} {chat:?}"
    );
    assert!(
        retry.size.width < chat.size.width / 4.,
        "{retry:?} {chat:?}"
    );
    // The toolkit's standard button is two rems high, and its rem is the theme's 14 px.
    assert_near(retry.size.height, 28., "a standard-size button");
}

#[gpui::test]
async fn a_failure_before_the_server_answers_names_the_url_and_offers_a_retry(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let unused = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("port is bound");
    let api_url = format!("http://{}/v1", unused.local_addr().expect("local address"));
    drop(unused);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &api_url, &[]);
    type_message(&mut visual, "Anyone home?");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("an error is shown");
    assert!(error.contains(&format!("{api_url}/completions")), "{error}");
    assert_eq!(
        composer_text(&view, &visual),
        "",
        "the message is on record, not in the composer"
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Anyone home?".to_owned())]
    );
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());
}

fn send_unavailable_reason(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| {
        chat.send_unavailable_reason(cx)
            .map(|reason| reason.to_string())
    })
}

#[gpui::test]
async fn send_is_disabled_without_an_open_session_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    type_message(&mut visual, "Anyone home?");

    assert_eq!(chat_shows(&view, &visual), None);
    assert_eq!(
        send_unavailable_reason(&view, &visual).as_deref(),
        Some("Open or start a session to send a message.")
    );
}

#[gpui::test]
async fn send_is_disabled_without_a_connection_and_gives_the_reason(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Chat", 0)]);
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Anyone home?");

    let reason = send_unavailable_reason(&view, &visual).expect("Send is disabled");
    assert_eq!(
        Some(reason.as_str()),
        chat_value(&view, &visual, |chat, _| chat
            .unavailable()
            .map(str::to_owned))
        .as_deref()
    );
    assert!(reason.contains("config.toml"), "{reason}");
    tab_past_the_chips(&view, &mut visual);
    assert!(
        !action_focused(&view, &mut visual),
        "Send is not a Tab stop"
    );
}

#[gpui::test]
async fn a_chat_without_loaded_settings_says_why_it_cannot_send_and_keeps_the_text(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Chat", 0)]);
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Anyone home?");
    press_enter(&mut visual);
    click(&mut visual, SEND_SELECTOR);

    let note = chat_value(&view, &visual, |chat, _| {
        chat.unavailable().map(str::to_owned)
    })
    .expect("the chat says why it cannot send");
    assert!(note.contains("config.toml"), "{note}");
    assert!(note.contains("failed to parse"), "{note}");
    assert!(rendered(&mut visual, UNAVAILABLE_SELECTOR).is_some());
    assert_eq!(composer_text(&view, &visual), "Anyone home?");
    assert_eq!(stored_messages(&ids[0]), Vec::new());
    assert!(
        runtime
            .block_on(server.received_requests())
            .expect("requests are recorded")
            .iter()
            .all(|request| request.url.path() != "/v1/completions"),
        "nothing was sent"
    );

    std::fs::write(
        adamantine_config::config_path(),
        format!("api_url = {:?}\n", mock_backend_url(&server)),
    )
    .expect("the malformed config is repaired on disk");
    open_settings(&mut visual);
    click(&mut visual, CLOSE_SELECTOR);

    assert_eq!(rendered(&mut visual, UNAVAILABLE_SELECTOR), None);
    focus_composer(&mut visual);
    press_enter(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&ids[0]).len() == 2);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn a_bearer_token_set_in_settings_is_sent_with_the_next_chat_request(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(header(
                "authorization",
                format!("Bearer {BEARER_TOKEN}").as_str(),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&["Welcome"])))
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    type_message(&mut visual, "Let me in");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    assert!(chat_value(&view, &visual, |chat, _| chat.can_retry()));

    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    type_into(&mut visual, Field::BearerToken.selector(), BEARER_TOKEN);
    click(&mut visual, CLOSE_SELECTOR);
    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Let me in".to_owned()),
            (Role::Assistant, "Welcome".to_owned())
        ]
    );
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let authorizations: Vec<Option<String>> = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| {
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        authorizations,
        [None, Some(format!("Bearer {BEARER_TOKEN}"))],
        "the first request went out before the token existed, the next one carries it"
    );
}

#[gpui::test]
async fn an_empty_reply_shows_a_retry_and_keeps_only_the_user_message(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["", "Here now"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "Are you there?");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    assert_eq!(
        chat_error(&view, &visual).as_deref(),
        Some("The model returned an empty reply")
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Are you there?".to_owned())]
    );
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Are you there?", "Here now"]);
    assert!(chat_error(&view, &visual).is_none());
}

#[gpui::test]
async fn retrying_a_failed_reply_answers_the_stored_message_without_sending_it_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("warming up"))
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Ready", " now"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    type_message(&mut visual, "Are you up?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    assert!(chat_value(&view, &visual, |chat, _| chat.can_retry()));

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    let expected = [
        (Role::User, "Are you up?".to_owned()),
        (Role::Assistant, "Ready now".to_owned()),
    ];
    assert_eq!(
        stored_messages(&id),
        expected,
        "one user message, one reply"
    );
    assert_eq!(shown_messages(&view, &visual), expected);
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, RETRY_SELECTOR), None);
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let completions = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .count();
    assert_eq!(completions, 2);
}

#[gpui::test]
async fn switching_sessions_mid_generation_keeps_the_partial_reply_in_the_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Other", 0), ("Busy", 0)]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
    type_message(&mut visual, "Please answer");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half of an answer");

    click_row(&mut visual, &ids[0]);
    wait_until(&mut visual, |_| stored_messages(&ids[1]).len() == 2);

    assert_eq!(
        stored_messages(&ids[1]),
        [
            (Role::User, "Please answer".to_owned()),
            (Role::Assistant, "Half of an answer".to_owned())
        ]
    );
    assert_eq!(
        stored_messages(&ids[0]),
        Vec::new(),
        "nothing lands in the new session"
    );
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(shown_messages(&view, &visual), Vec::new());
    assert!(!is_generating(&view, &visual));
    assert_eq!(draft(&view, &visual), None);
    wait_until(&mut visual, |_| stream.client_left());
    click_row(&mut visual, &ids[1]);
    assert_eq!(shown_messages(&view, &visual).len(), 2);
}

#[gpui::test]
async fn showing_the_open_session_again_keeps_a_retried_reply_off_the_screen(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["New answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "r");
    wait_for_draft(&view, &mut visual, "New answer");

    click_row(&mut visual, &id);

    assert_eq!(
        shown_messages(&view, &visual),
        [(Role::User, "Question".to_owned())],
        "the reply being replaced stays off the screen"
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Question".to_owned()),
            (Role::Assistant, "New answer".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_message_is_stored_exactly_as_typed_including_its_outer_whitespace(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    type_message(&mut visual, "  indented code:\n    x = 1  ");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "  indented code:\n    x = 1  ".to_owned())
    );
}

/// Takes the write lock of the data directory's database from another connection, as a second
/// window or an `admc` writing at the same time would. The lock is held until the returned
/// sender is used or dropped; the handle ends once it is released.
fn hold_write_lock() -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let path = adamantine_config::data_dir().join("data.db");
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let other = Database::open(&path, None).expect("second connection opens");
        other
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the write lock is taken");
        held_tx.send(()).expect("the test waits for the lock");
        release_rx.recv().ok();
        other
            .execute_batch("COMMIT")
            .expect("the write lock is released");
    });
    held_rx.recv().expect("the lock holder starts");
    (release_tx, holder)
}

#[gpui::test]
async fn switching_sessions_before_the_request_starts_sends_no_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Answer"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Other", 0), ("Busy", 0)]);
    let (view, mut visual) = open_chatting(cx, &format!("{}/v1", server.uri()), startup);
    let (release, holder) = hold_write_lock();
    type_message(&mut visual, "Please answer");
    press_enter(&mut visual);

    click_row(&mut visual, &ids[0]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |_| !stored_messages(&ids[1]).is_empty());
    type_message(&mut visual, "Next question");
    press_enter(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&ids[0]).len() == 2);

    assert_eq!(
        stored_messages(&ids[1]),
        [(Role::User, "Please answer".to_owned())],
        "the message is kept and no reply is started for it"
    );
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let completions: Vec<_> = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .collect();
    assert_eq!(completions.len(), 1, "only the second message is requested");
    assert!(
        String::from_utf8_lossy(&completions[0].body).contains("Next question"),
        "the one request is for the session now open"
    );
}

#[gpui::test]
async fn shift_enter_adds_a_line_and_enter_sends_every_line(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    focus_composer(&mut visual);

    visual.simulate_input("first line");
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("second line");
    visual.run_until_parked();

    assert_eq!(composer_text(&view, &visual), "first line\nsecond line");
    assert_eq!(
        stored_messages(&id),
        Vec::new(),
        "shift-enter does not send"
    );

    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "first line\nsecond line".to_owned())
    );
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let completion = requests
        .iter()
        .find(|request| request.url.path() == "/v1/completions")
        .expect("a completion was requested");
    assert!(
        String::from_utf8_lossy(&completion.body).contains("first line\\nsecond line"),
        "the whole message is in the prompt"
    );
}

fn scroll_list(visual: &mut VisualTestContext, delta_y: f32) {
    let list = rendered(visual, MESSAGE_LIST_SELECTOR).expect("the message list renders");
    visual.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
}

fn following(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_following())
}

fn at_bottom(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_at_bottom())
}

#[gpui::test]
async fn the_list_follows_new_text_only_while_it_is_at_the_bottom(cx: &mut TestAppContext) {
    let long_reply: Vec<String> = (0..120).map(|line| format!("line {line}\n")).collect();
    let more: Vec<String> = (0..40).map(|line| format!("more {line}\n")).collect();
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![long_reply, more]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Write a lot");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.contains("line 119"))
    });
    visual.run_until_parked();

    assert!(following(&view, &visual));
    assert!(at_bottom(&view, &visual), "the end of the reply is in view");

    scroll_list(&mut visual, 600.0);
    assert!(!following(&view, &visual), "scrolling up stops following");
    assert!(!at_bottom(&view, &visual));

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.contains("more 39"))
    });
    visual.run_until_parked();
    assert!(!following(&view, &visual));
    assert!(
        !at_bottom(&view, &visual),
        "new text does not pull the view away from what is being read"
    );

    scroll_list(&mut visual, -100_000.0);
    assert!(
        following(&view, &visual),
        "returning to the bottom resumes following"
    );
    assert!(at_bottom(&view, &visual));

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// The word the mock tokenizer counts, so that a count says which words a prompt held, however
/// the instruct preset wraps them.
const COUNTED_WORD: &str = "zebra";
const PROBED_CONTEXT_SIZE: usize = 8192;
/// How the strip ends when no server reports a context size: with the default configured limit.
const DEFAULT_LIMIT_SUFFIX: &str = " / 131,072 tokens";
const COUNT_PAUSE: Duration = Duration::from_millis(500);

/// A server that reports a model, a context of `context_size` tokens, and a tokenizer that finds
/// one token for each [`COUNTED_WORD`] plus `base_tokens`.
fn probed_server(runtime: &Runtime, context_size: usize, base_tokens: usize) -> MockServer {
    let server = runtime.block_on(MockServer::start());
    mock_models(runtime, &server, models_response());
    mock_props_and_tokenizer(runtime, &server, context_size, base_tokens);
    server
}

fn mock_props_and_tokenizer(
    runtime: &Runtime,
    server: &MockServer,
    context_size: usize,
    base_tokens: usize,
) {
    runtime.block_on(async {
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "default_generation_settings": { "n_ctx": context_size }
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(move |request: &wiremock::Request| counted_words(request, base_tokens))
            .mount(server)
            .await;
    });
}

fn counted_words(request: &wiremock::Request, base_tokens: usize) -> ResponseTemplate {
    let body: serde_json::Value = request.body_json().expect("tokenize request is JSON");
    let words = body["content"]
        .as_str()
        .expect("tokenize request has content")
        .matches(COUNTED_WORD)
        .count();
    ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; base_tokens + words] }))
}

fn requests_to(runtime: &Runtime, server: &MockServer, request_path: &str) -> usize {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == request_path)
        .count()
}

/// Lets the pause before a count pass until the context strip reads as `expected` accepts.
fn wait_for_strip(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    expected: impl Fn(&str) -> bool,
) {
    let mut last = String::new();
    for _ in 0..STRIP_WAIT_STEPS {
        visual.executor().advance_clock(COUNT_PAUSE);
        visual.run_until_parked();
        last = context_strip(view, visual);
        if expected(&last) {
            return;
        }
        std::thread::sleep(WAIT_STEP);
    }
    panic!("the context strip still reads {last:?}");
}

const STRIP_WAIT_STEPS: u32 = 400;

fn wait_for_strip_reading(view: &Entity<AppView>, visual: &mut VisualTestContext, expected: &str) {
    wait_for_strip(view, visual, |strip| strip == expected);
}

/// The count a context strip shows, without the context size or the unit. `None` while the
/// strip shows that the prompt is not counted yet.
fn strip_count(strip: &str) -> Option<usize> {
    strip
        .split(' ')
        .next()
        .expect("the strip starts with the count")
        .replace(',', "")
        .parse()
        .ok()
}

#[gpui::test]
async fn a_prompt_that_cannot_be_counted_shows_an_ellipsis_for_its_count(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    type_message(&mut visual, "Anyone home?");

    assert_eq!(context_strip(&view, &visual), "\u{2026} tokens");
}

#[gpui::test]
async fn a_server_probed_at_startup_gives_the_strip_its_context_size_and_tokenizer(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 1280);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();

    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[
            (Role::User, "one zebra"),
            (Role::Assistant, "zebra and zebra"),
        ],
    );

    wait_for_strip_reading(&view, &mut visual, "1,283 / 8,192 tokens");
    assert!(rendered(&mut visual, CONTEXT_STRIP_SELECTOR).is_some());
}

#[gpui::test]
async fn the_strip_names_the_configured_limit_when_it_is_smaller_than_the_servers(
    cx: &mut TestAppContext,
) {
    const SERVER_CONTEXT_SIZE: usize = 32_768;
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, SERVER_CONTEXT_SIZE, 11);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        summarization: SummarizationConfig {
            context_size: PROBED_CONTEXT_SIZE,
            ..SummarizationConfig::default()
        },
        ..Config::default()
    };

    let (view, mut visual, _) = open_chat_configured(cx, config, &mock_backend_url(&server), &[]);

    wait_until(&mut visual, |visual| {
        backend(&view, visual).context_size == Some(SERVER_CONTEXT_SIZE)
    });
    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");
}

#[gpui::test]
async fn the_strip_recounts_the_whole_prompt_as_the_draft_changes(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 0);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "one zebra"), (Role::Assistant, "noted")],
    );
    wait_for_strip_reading(&view, &mut visual, "1 / 8,192 tokens");

    type_message(&mut visual, "two zebra zebra");
    wait_for_strip_reading(&view, &mut visual, "3 / 8,192 tokens");

    visual.simulate_input(" zebra");
    wait_for_strip_reading(&view, &mut visual, "4 / 8,192 tokens");

    visual.simulate_keystrokes("ctrl-a backspace");
    wait_for_strip_reading(&view, &mut visual, "1 / 8,192 tokens");
}

#[gpui::test]
async fn a_session_with_history_is_counted_before_typing_and_again_when_another_opens(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let long_message = "a long story ".repeat(200);
    let (view, mut visual, id) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, long_message.as_str())],
    );
    assert_eq!(composer_text(&view, &visual), "");

    // The character estimate puts the 2600 characters of history above 700 tokens.
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count > 0) && strip.ends_with(DEFAULT_LIMIT_SUFFIX)
    });
    let with_history = strip_count(&context_strip(&view, &visual)).expect("the prompt is counted");
    assert!(with_history > 700, "{with_history}");

    submit(&mut visual, "/clear");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| {
            view.open_session_id().is_some_and(|open| open != id)
        })
    });
    // The new chat holds no history, only what every prompt starts with.
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| (1..700).contains(&count))
    });
}

#[gpui::test]
async fn changing_the_server_url_in_settings_probes_the_new_server(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let first = probed_server(&runtime, PROBED_CONTEXT_SIZE, 11);
    let second = probed_server(&runtime, MOCK_CONTEXT_SIZE, 22);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&first), &[]);
    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");

    open_settings_at(&mut visual, Section::Connection);
    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        &mock_backend_url(&second),
    );
    keys(&mut visual, "escape");

    wait_for_strip_reading(&view, &mut visual, "22 / 4,096 tokens");
}

#[gpui::test]
async fn a_probe_of_a_replaced_server_is_ignored(cx: &mut TestAppContext) {
    const SLOW_ANSWER: Duration = Duration::from_millis(1500);
    let runtime = Runtime::new().expect("test runtime starts");
    let slow = runtime.block_on(MockServer::start());
    mock_models(&runtime, &slow, models_response().set_delay(SLOW_ANSWER));
    mock_props_and_tokenizer(&runtime, &slow, PROBED_CONTEXT_SIZE, 11);
    let fast = probed_server(&runtime, MOCK_CONTEXT_SIZE, 22);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&slow), &[]);
    open_settings_at(&mut visual, Section::Connection);
    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        &mock_backend_url(&fast),
    );
    keys(&mut visual, "escape");
    wait_for_strip_reading(&view, &mut visual, "22 / 4,096 tokens");

    // The slow server's probe goes on to its last request; nothing it reports may land.
    wait_until(&mut visual, |_| requests_to(&runtime, &slow, "/props") > 0);
    for _ in 0..20 {
        visual.executor().advance_clock(COUNT_PAUSE);
        visual.run_until_parked();
        std::thread::sleep(WAIT_STEP);
    }
    assert_eq!(context_strip(&view, &visual), "22 / 4,096 tokens");
    assert_eq!(
        backend(&view, &visual).context_size,
        Some(MOCK_CONTEXT_SIZE)
    );
}

#[gpui::test]
async fn a_setting_that_leaves_the_connection_alone_does_not_probe_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 11);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");

    open_settings(&mut visual);
    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    keys(&mut visual, "escape");

    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");
    assert_eq!(requests_to(&runtime, &server, "/v1/models"), 1);
}

#[gpui::test]
async fn a_tokenizer_that_stops_answering_leaves_an_estimate_until_a_probe_finds_it_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    let answering = Arc::new(AtomicBool::new(true));
    let still_answering = answering.clone();
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(move |request: &wiremock::Request| {
                if still_answering.load(Ordering::SeqCst) {
                    counted_words(request, 5000)
                } else {
                    ResponseTemplate::new(500)
                }
            })
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    wait_for_strip_reading(&view, &mut visual, "5,000 / 131,072 tokens");

    answering.store(false, Ordering::SeqCst);
    type_message(&mut visual, "hello");
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count < 5000)
    });
    let probes = requests_to(&runtime, &server, "/v1/models");

    answering.store(true, Ordering::SeqCst);
    visual.simulate_input(" again");

    wait_for_strip_reading(&view, &mut visual, "5,000 / 131,072 tokens");
    assert_eq!(requests_to(&runtime, &server, "/v1/models"), probes + 1);
}

#[gpui::test]
async fn a_server_down_at_startup_is_probed_again_at_the_next_count(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    let up = Arc::new(AtomicBool::new(false));
    let still_up = up.clone();
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(move |_: &wiremock::Request| {
                if still_up.load(Ordering::SeqCst) {
                    models_response()
                } else {
                    ResponseTemplate::new(503)
                }
            })
            .mount(&server),
    );
    mock_props_and_tokenizer(&runtime, &server, PROBED_CONTEXT_SIZE, 11);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    wait_until(&mut visual, |visual| {
        matches!(backend(&view, visual).model, ModelStatus::Failed(_))
    });

    up.store(true, Ordering::SeqCst);
    type_message(&mut visual, "hello");

    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");
    assert_eq!(
        backend(&view, &visual).model,
        ModelStatus::Ready(MOCK_MODEL.to_owned())
    );
}

const ADA_CARD: &str = r#"{
    "name": "Ada Lovelace",
    "description": "{{char}} is a mathematician who writes to {{user}}.",
    "personality": "Precise",
    "scenario": "",
    "first_mes": "Good day, {{user}}. Shall we compute?",
    "mes_example": ""
}"#;

const BOB_CARD: &str = r#"{
    "name": "Bob Builder",
    "description": "A builder.",
    "personality": "",
    "scenario": "",
    "first_mes": "",
    "mes_example": ""
}"#;

/// Imports a card the way `admc import` does: parsed from card JSON and stored under the slug of
/// its name. Returns the slug.
fn import_card(db: &Database, json: &str) -> String {
    let card = adamantine_core::character::parse_card_json(json).expect("the card parses");
    let slug = adamantine_core::character::slugify(&card.name);
    db.insert_character(&slug, &card)
        .expect("the card is stored");
    slug
}

fn import_persona(db: &Database, name: &str, text: &str) -> String {
    let slug = adamantine_core::character::slugify(name);
    db.insert_persona(
        &slug,
        &adamantine_core::persona::PersonaFile {
            name: name.to_owned(),
            persona: text.to_owned(),
        },
    )
    .expect("the persona is stored");
    slug
}

/// A plaintext start-up whose database holds the Ada and Bob cards, the persona Charles, and one
/// stored session holding `messages`. Returns the session id.
fn startup_with_roles(messages: &[(Role, &str)]) -> (Startup, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ADA_CARD);
    import_card(&db, BOB_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    let mut session = adamantine_core::session::Session::default();
    let mut parent = None;
    for (role, text) in messages {
        let message = adamantine_core::session::Message::new(*role, (*text).to_owned());
        parent = Some(session.tree.push(parent, message));
    }
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session).expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id)
}

fn composer_chips(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<ComposerChips> {
    view.read_with(visual, |view, cx| view.chat().read(cx).chips().clone())
}

fn chips_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&ComposerChips) -> T,
) -> T {
    composer_chips(view, visual).read_with(visual, |chips, _| read(chips))
}

fn chosen_roles(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Chosen> {
    chips_value(view, visual, |chips| chips.chosen().cloned())
}

fn offered_characters(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chips_value(view, visual, |chips| {
        chips
            .characters()
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    })
}

fn offered_personas(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chips_value(view, visual, |chips| {
        chips
            .personas()
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    })
}

fn chip_label(view: &Entity<AppView>, visual: &VisualTestContext, kind: ChipKind) -> String {
    chips_value(view, visual, |chips| chips.label(kind).to_string())
}

fn open_menu(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<ChipKind> {
    chips_value(view, visual, ComposerChips::open_menu_kind)
}

fn chip_focused(view: &Entity<AppView>, visual: &mut VisualTestContext, kind: ChipKind) -> bool {
    let chips = composer_chips(view, visual);
    visual.update(|window, cx| chips.read(cx).chip_focused(kind, window))
}

fn composer_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).composer_focus(cx).is_focused(window))
}

fn press(visual: &mut VisualTestContext, keystrokes: &str) {
    visual.simulate_keystrokes(keystrokes);
    settle_stored_work(visual);
}

/// Waits for the sampling preset reads and writes, the wizard's new chat, and the session reads
/// and writes, that opening the app or an input started on the GUI's tokio runtime. Every other
/// kind of work is left in flight.
fn settle_stored_work(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    // A save asked for on the way out closes the window, so the windows are looked up each time.
    let busy = |visual: &mut VisualTestContext| {
        visual.windows().into_iter().any(|window| {
            visual
                .update_window(window, |_, window, cx| {
                    let root = window.root::<Root>().flatten()?;
                    let view = root.read(cx).view().clone().downcast::<AppView>().ok()?;
                    let view = view.read(cx);
                    Some(
                        view.sampling_presets_busy()
                            || view.new_chat_is_storing()
                            || view.sessions_busy(),
                    )
                })
                .is_ok_and(|busy| busy == Some(true))
        })
    };
    if busy(visual) {
        wait_until(visual, |visual| !busy(visual));
    }
}

fn chevron_rendered(visual: &mut VisualTestContext, kind: ChipKind, open: bool) -> bool {
    rendered(visual, leak(chip_chevron_selector(kind, open))).is_some()
}

fn stored_roles(id: &str) -> (Option<String>, Option<String>) {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let session = sessions_store::open_session(&db, id).expect("session opens");
    (session.character, session.persona)
}

/// Opens a menu by clicking `opener` and picks the entry named by `option`.
fn pick(visual: &mut VisualTestContext, opener: &'static str, option: String) {
    click(visual, opener);
    click(visual, leak(option));
}

fn completion_prompts(runtime: &Runtime, server: &MockServer) -> Vec<String> {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).expect("the request body is JSON");
            body["prompt"]
                .as_str()
                .expect("the prompt is text")
                .to_owned()
        })
        .collect()
}

fn chat_server(runtime: &Runtime) -> MockServer {
    let server = start_mock_backend(runtime);
    mount_completions(
        runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    server
}

fn send_message(view: &Entity<AppView>, visual: &mut VisualTestContext, text: &str) {
    type_message(visual, text);
    press_enter(visual);
    wait_for_idle_chat(view, visual);
}

#[gpui::test]
async fn the_chips_sit_under_the_composer_and_list_the_stored_characters(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        offered_characters(&view, &visual),
        ["Ada Lovelace", "Bob Builder"]
    );
    assert_eq!(offered_personas(&view, &visual), ["Charles"]);
    assert_eq!(chosen_roles(&view, &visual), Some(Chosen::default()));
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Character),
        "No character"
    );
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    for selector in [
        CHARACTER_CHIP_SELECTOR,
        PERSONA_CHIP_SELECTOR,
        SAMPLING_CHIP_SELECTOR,
    ] {
        let chip = rendered(&mut visual, selector).expect("the chip renders");
        assert!(chip.top() >= composer.bottom(), "{selector} {chip:?}");
        assert!(chip.right() <= chat.right(), "{selector} {chip:?}");
    }
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));

    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    assert!(chevron_rendered(&mut visual, ChipKind::Character, true));
    assert!(!chevron_rendered(&mut visual, ChipKind::Character, false));
    for option in [None, Some("ada-lovelace"), Some("bob-builder")] {
        let selector = leak(character_option_selector(option));
        assert!(rendered(&mut visual, selector).is_some(), "{selector}");
    }
}

#[gpui::test]
async fn a_chip_menu_closes_by_the_chip_by_escape_or_by_a_click_outside(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    click(&mut visual, SIDEBAR_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));
    assert!(rendered(&mut visual, leak(character_option_selector(None))).is_none());
}

#[gpui::test]
async fn only_the_active_row_of_a_chip_menu_is_checked(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for chosen in [None, Some("bob-builder")] {
        click(&mut visual, CHARACTER_CHIP_SELECTOR);
        let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
        for option in [None, Some("ada-lovelace"), Some("bob-builder")] {
            let row = rendered(&mut visual, leak(character_option_selector(option)))
                .expect("the row renders");
            assert_eq!(
                row.contains(&checked.center()),
                option == chosen,
                "{option:?} while {chosen:?} is chosen"
            );
        }
        click(
            &mut visual,
            leak(character_option_selector(Some("bob-builder"))),
        );
    }
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Character),
        "Bob Builder"
    );
}

#[gpui::test]
async fn the_character_and_persona_menus_have_a_heading_and_check_on_the_left(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    for (chip, heading, active) in [
        (
            CHARACTER_CHIP_SELECTOR,
            "CHARACTER",
            character_option_selector(Some("ada-lovelace")),
        ),
        (
            PERSONA_CHIP_SELECTOR,
            "PERSONA",
            persona_option_selector(None),
        ),
    ] {
        click(&mut visual, chip);

        let heading = rendered(&mut visual, heading).expect("the menu shows its heading");
        let row = rendered(&mut visual, leak(active)).expect("the active row renders");
        let check = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
        assert_eq!(heading.size, size(px(310.), px(27.)), "{chip}");
        assert_eq!(row.size, size(px(310.), px(48.)), "{chip}");
        assert_eq!(check.size, size(px(14.), px(14.)), "{chip}");
        assert_eq!(check.left(), row.left() + px(8.), "{chip}");
        assert!(row.contains(&check.center()), "{chip}");
        press(&mut visual, "escape");
    }
}

#[gpui::test]
async fn the_chips_have_the_stored_pictures_of_characters_and_personas(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let picture = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        adamantine_app::characters::set_character_picture(db, "ada-lovelace", picture)
            .expect("the character picture is stored");
        adamantine_app::characters::set_persona_picture(db, "charles", picture)
            .expect("the persona picture is stored");
    });

    new_blank_chat(&mut visual);

    for (kind, slug, expected) in [
        (ChipKind::Character, "ada-lovelace", true),
        (ChipKind::Character, "bob-builder", false),
        (ChipKind::Persona, "charles", true),
    ] {
        assert_eq!(
            chips_value(&view, &visual, |chips| chips.picture(kind, slug).is_some()),
            expected,
            "{slug}"
        );
    }
}

#[gpui::test]
async fn an_unchanged_persona_picture_is_not_read_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let picture = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        adamantine_app::characters::set_persona_picture(db, "charles", picture)
            .expect("the persona picture is stored");
    });
    let shown = |view: &Entity<AppView>, visual: &VisualTestContext| {
        chips_value(view, visual, |chips| {
            chips.picture(ChipKind::Persona, "charles").cloned()
        })
        .expect("the chips have the persona picture")
    };
    new_blank_chat(&mut visual);
    let first = shown(&view, &visual);
    // Bytes that change under the same content key show up only if they are read again.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute("UPDATE personas SET picture_png = x'00'", [])
        .expect("the bytes are replaced");

    new_blank_chat(&mut visual);

    assert!(Arc::ptr_eq(&first, &shown(&view, &visual)));
}

#[gpui::test]
async fn the_chips_follow_the_composer_in_tab_order_and_choose_by_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    focus_composer(&mut visual);

    press(&mut visual, "tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));

    activate_focused(&mut visual);
    assert_eq!(
        stored_roles(&id),
        (None, None),
        "nothing is highlighted yet"
    );

    type_into_focus(&mut visual, "ada");
    assert!(
        rendered(
            &mut visual,
            leak(character_option_selector(Some("bob-builder")))
        )
        .is_none(),
        "the menu is filtered by what is typed"
    );
    activate_focused(&mut visual);

    assert_eq!(stored_roles(&id).0.as_deref(), Some("ada-lovelace"));
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));

    press(&mut visual, "tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Persona));
    press(&mut visual, "down down");
    activate_focused(&mut visual);

    assert_eq!(stored_roles(&id).1.as_deref(), Some("charles"));
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));

    press(&mut visual, "shift-tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    press(&mut visual, "shift-tab");
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn without_a_character_the_persona_chip_is_disabled_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        chip_label(&view, &visual, ChipKind::Persona),
        "Choose a character first"
    );
    click(&mut visual, PERSONA_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(rendered(&mut visual, leak(persona_option_selector(None))).is_none());
    submit(&mut visual, "/persona");
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Choose a character first")
    );

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    assert_eq!(chip_label(&view, &visual, ChipKind::Persona), "No persona");
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );
    assert_eq!(chip_label(&view, &visual, ChipKind::Persona), "Charles");

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(None),
    );
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Persona),
        "Choose a character first"
    );
    click(&mut visual, PERSONA_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(stored_roles(&id), (None, Some("charles".to_owned())));
}

#[gpui::test]
async fn a_group_chat_has_characters_so_its_persona_chip_is_enabled(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ADA_CARD);
    import_card(&db, BOB_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    let group = adamantine_core::session::Session {
        characters: ["ada-lovelace", "bob-builder"]
            .map(|slug| adamantine_core::group_chat::CharacterAttachment::new(slug.to_owned()))
            .into(),
        ..adamantine_core::session::Session::default()
    };
    db.insert_session(&adamantine_core::session::generate_session_id(), &group)
        .expect("the group is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    click(&mut visual, PERSONA_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Persona));
}

#[gpui::test]
async fn choosing_a_character_changes_the_session_and_the_next_prompt_carries_the_card(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    assert_eq!(stored_roles(&id), (Some("ada-lovelace".to_owned()), None));
    assert_eq!(
        chosen_roles(&view, &visual),
        Some(Chosen {
            character: Some("ada-lovelace".to_owned()),
            persona: None,
            group: false
        })
    );
    assert_eq!(
        stored_sessions()[0].character.as_deref(),
        Some("Ada Lovelace")
    );
    assert_eq!(chat_shows(&view, &visual), Some((CHAT_NAME.to_owned(), 0)));
    send_message(&view, &mut visual, "How are you?");
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Ada Lovelace is a mathematician who writes to User."),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("How are you?"), "{}", prompts[0]);
}

#[gpui::test]
async fn choosing_a_persona_changes_the_session_and_the_next_prompt_carries_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );

    assert_eq!(
        stored_roles(&id),
        (Some("ada-lovelace".to_owned()), Some("charles".to_owned()))
    );
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.persona),
        Some(Some("charles".to_owned()))
    );
    send_message(&view, &mut visual, "Hello there");
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("The user's name is Charles. An inventor of engines."),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[0].contains("Ada Lovelace is a mathematician who writes to Charles."),
        "{}",
        prompts[0]
    );
}

#[gpui::test]
async fn choosing_none_clears_the_character_and_the_persona(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("bob-builder")),
    );
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );
    assert_eq!(
        stored_roles(&id),
        (Some("bob-builder".to_owned()), Some("charles".to_owned()))
    );

    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(None),
    );
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(None),
    );

    assert_eq!(stored_roles(&id), (None, None));
    assert_eq!(chosen_roles(&view, &visual), Some(Chosen::default()));
}

#[gpui::test]
async fn changing_the_character_of_a_session_with_messages_leaves_them_as_they_are(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[
        (Role::User, "Is anyone there?"),
        (Role::Assistant, "Yes, I am here."),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let before = shown_messages(&view, &visual);

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    assert_eq!(stored_roles(&id).0.as_deref(), Some("ada-lovelace"));
    assert_eq!(shown_messages(&view, &visual), before);
    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Is anyone there?".to_owned()),
            (Role::Assistant, "Yes, I am here.".to_owned())
        ]
    );
}

#[gpui::test]
async fn the_chips_show_each_sessions_own_choice(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    new_blank_chat(&mut visual);

    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(chosen_roles(&view, &visual), Some(Chosen::default()));
    click_row(&mut visual, &first);
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.character),
        Some(Some("ada-lovelace".to_owned()))
    );
}

#[gpui::test]
async fn a_new_chat_with_a_character_starts_from_its_greeting_and_is_listed_under_its_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_chat_with(&view, &mut visual, ADA_SLUG);

    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, User. Shall we compute?".to_owned()
        )]
    );
    assert_eq!(
        chat_shows(&view, &visual),
        Some(("Ada Lovelace".to_owned(), 1))
    );
    assert!(listed_names(&view, &visual).contains(&"Ada Lovelace".to_owned()));
    let listed = stored_sessions();
    let summary = listed
        .iter()
        .find(|summary| summary.id == created)
        .expect("the session is stored");
    assert_eq!(summary.character.as_deref(), Some("Ada Lovelace"));
    assert_eq!(stored_roles(&created).0.as_deref(), Some("ada-lovelace"));
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.character),
        Some(Some("ada-lovelace".to_owned()))
    );
}

#[gpui::test]
async fn slash_clear_starts_a_blank_session_without_the_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);

    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(shown_messages(&view, &visual), Vec::new());
    assert_eq!(stored_roles(&created), (None, None));
}

/// Saves a config that points at `server` and names `default_persona`.
fn save_chat_config(server: &MockServer, default_persona: Option<&str>) {
    adamantine_config::save(&Config {
        api_url: Some(mock_backend_url(server)),
        default_persona: default_persona.map(str::to_owned),
        ..Config::default()
    })
    .expect("config is saved");
}

fn sidebar_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).error().map(str::to_owned)
    })
}

fn roles_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chips_value(view, visual, |chips| chips.error().map(str::to_owned))
}

#[gpui::test]
async fn new_chats_start_with_the_default_persona_and_the_prompt_carries_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    save_chat_config(&server, Some("charles"));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);

    let blank = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(blank, first);
    assert_eq!(stored_roles(&blank), (None, Some("charles".to_owned())));
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.persona),
        Some(Some("charles".to_owned()))
    );

    new_chat_with(&view, &mut visual, ADA_SLUG);

    let with_character = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(with_character, blank);
    assert_eq!(
        stored_roles(&with_character),
        (Some("ada-lovelace".to_owned()), Some("charles".to_owned()))
    );
    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, Charles. Shall we compute?".to_owned()
        )]
    );
    send_message(&view, &mut visual, "How are you?");
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("The user's name is Charles. An inventor of engines."),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("Good day, Charles."), "{}", prompts[0]);
}

#[gpui::test]
async fn a_default_persona_chosen_for_a_blank_chat_reaches_the_prompt_once_a_character_is_picked(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    save_chat_config(&server, Some("charles"));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_blank_chat(&mut visual);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("bob-builder")),
    );

    send_message(&view, &mut visual, "Hello");

    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("The user's name is Charles. An inventor of engines."),
        "{}",
        prompts[0]
    );
}

#[gpui::test]
async fn a_default_persona_that_is_not_stored_refuses_new_chats_and_says_so(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    save_chat_config(&server, Some("ghost"));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);
    let plain = sidebar_error(&view, &visual).expect("the refusal is shown");

    assert!(plain.contains("ghost"), "{plain}");
    assert!(plain.contains("default_persona"), "{plain}");
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), Some(first));
}

#[gpui::test]
async fn a_greeting_follows_the_persona_chosen_after_the_chat_was_created(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_chat_with(&view, &mut visual, ADA_SLUG);
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, User. Shall we compute?".to_owned()
        )]
    );

    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );

    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, Charles. Shall we compute?".to_owned()
        )]
    );
    assert_eq!(
        stored_messages(&created),
        [(
            Role::Assistant,
            "Good day, {{user}}. Shall we compute?".to_owned()
        )]
    );
    send_message(&view, &mut visual, "Splendid");
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("Good day, Charles. Shall we compute?"),
        "{}",
        prompts[0]
    );
    assert!(!prompts[0].contains("{{user}}"), "{}", prompts[0]);
}

fn corrupt_stored_card(slug: &str) {
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE characters SET alternate_greetings = 'not json' WHERE slug = ?1",
            [slug],
        )
        .expect("the card is corrupted");
}

#[gpui::test]
async fn an_unreadable_card_is_listed_but_cannot_be_chosen_and_the_others_still_can(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    corrupt_stored_card("bob-builder");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    let listed = chips_value(&view, &visual, |chips| {
        chips
            .characters()
            .iter()
            .map(|entry| (entry.slug.clone(), entry.problem.is_some()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        listed,
        [
            ("ada-lovelace".to_owned(), false),
            ("bob-builder".to_owned(), true)
        ]
    );
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    click(
        &mut visual,
        leak(character_option_selector(Some("bob-builder"))),
    );
    assert_eq!(stored_roles(&id), (None, None));

    click(
        &mut visual,
        leak(character_option_selector(Some("ada-lovelace"))),
    );

    assert_eq!(stored_roles(&id).0.as_deref(), Some("ada-lovelace"));
}

#[gpui::test]
async fn when_the_characters_cannot_be_listed_the_chips_follow_the_open_session_and_are_disabled(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    new_blank_chat(&mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE characters RENAME TO characters_gone")
        .expect("the table is renamed");

    click_row(&mut visual, &first);

    assert_eq!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.character),
        Some(Some("ada-lovelace".to_owned()))
    );
    assert!(roles_error(&view, &visual).is_some());
    let banner = rendered(&mut visual, DOCKED_BANNER_SELECTOR).unwrap();
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).unwrap();
    assert!(banner.bottom() <= composer.top());
    let button = rendered(&mut visual, REVIEW_SESSION_ROLES_SELECTOR).unwrap();
    let viewport = visual.update(|window, _| window.viewport_size());
    assert!(
        button.right() <= viewport.width && button.bottom() <= viewport.height,
        "{button:?} falls outside {viewport:?}"
    );
    click(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert_eq!(
        open_menu(&view, &visual),
        None,
        "the disabled chip does not open"
    );
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert!(
        rendered(&mut visual, leak(character_option_selector(None))).is_none(),
        "the disabled chip does not open"
    );

    click_row(&mut visual, &second);
    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);

    assert_eq!(
        chosen_roles(&view, &visual),
        Some(Chosen::default()),
        "the chip shows the open session's own choice, not the previous one"
    );
    assert!(roles_error(&view, &visual).is_some());
}

#[gpui::test]
async fn review_roles_opens_the_character_chips_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    new_blank_chat(&mut visual);
    corrupt_stored_card("ada-lovelace");
    click_row(&mut visual, &first);

    click(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    assert!(rendered(&mut visual, leak(character_option_selector(None))).is_some());
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
}

#[gpui::test]
async fn escape_closes_a_chip_menu_without_stopping_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Tell me a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    submit(&mut visual, "/character");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));

    press(&mut visual, "escape");

    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));
    assert!(is_generating(&view, &visual));
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// Serves one streamed reply per completions request, in the order given.
fn mount_replies(runtime: &Runtime, server: &MockServer, replies: &[&str]) {
    for reply in replies {
        runtime.block_on(
            Mock::given(method("POST"))
                .and(path("/v1/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&[reply])))
                .up_to_n_times(1)
                .mount(server),
        );
    }
}

fn branch_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<Option<String>> {
    chat_value(view, visual, |chat, _| {
        chat.messages()
            .iter()
            .map(|message| message.branch_label())
            .collect()
    })
}

fn shown_texts(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    shown_messages(view, visual)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

/// Opens the editor of message `index` and appends `addition` to its text.
fn open_editor_and_append(visual: &mut VisualTestContext, index: usize, addition: &str) {
    click(visual, leak(edit_selector(index)));
    visual.simulate_input(addition);
    visual.run_until_parked();
}

#[gpui::test]
async fn retrying_a_reply_adds_a_second_one_shown_as_2_of_2_and_previous_shows_the_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");
    assert_eq!(branch_labels(&view, &visual), [None, None]);
    assert_eq!(
        rendered(&mut visual, leak(branch_indicator_selector(1))),
        None
    );

    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "second answer".to_owned())
        ]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert!(rendered(&mut visual, leak(branch_indicator_selector(1))).is_some());
    assert_eq!(stored_messages(&id).len(), 3, "the first reply is kept");

    click(&mut visual, leak(previous_selector(1)));

    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("1/2".to_owned())]
    );
    click(&mut visual, leak(next_selector(1)));
    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);
}

#[gpui::test]
async fn editing_a_user_message_branches_and_answers_it_and_the_old_branch_stays_reachable(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");

    open_editor_and_append(&mut visual, 0, " a story");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Tell me a story", "beta"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("2/2".to_owned()), None]
    );
    assert_eq!(stored_messages(&id).len(), 4);
    let prompts = completion_prompts(&runtime, &server);
    assert!(prompts[1].contains("Tell me a story"), "{}", prompts[1]);
    assert!(!prompts[1].contains("alpha"), "{}", prompts[1]);

    click(&mut visual, leak(previous_selector(0)));

    assert_eq!(shown_texts(&view, &visual), ["Tell me", "alpha"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("1/2".to_owned()), None]
    );
}

#[gpui::test]
async fn the_save_button_commits_an_edit_and_escape_cancels_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");

    open_editor_and_append(&mut visual, 0, " nothing");
    visual.simulate_keystrokes("escape");

    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert_eq!(rendered(&mut visual, EDIT_SAVE_SELECTOR), None);
    assert_eq!(stored_messages(&id).len(), 2, "cancelling stores nothing");
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);

    open_editor_and_append(&mut visual, 0, " a story");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
    click(&mut visual, EDIT_SAVE_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Tell me a story", "beta"]);
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
}

#[gpui::test]
async fn saving_an_edit_that_changed_nothing_stores_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");

    click(&mut visual, leak(edit_selector(0)));
    click(&mut visual, EDIT_SAVE_SELECTOR);
    visual.run_until_parked();

    assert_eq!(stored_messages(&id).len(), 2);
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);
}

#[gpui::test]
async fn editing_an_assistant_message_branches_without_sending_a_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");

    open_editor_and_append(&mut visual, 1, " and more");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    assert_eq!(shown_texts(&view, &visual), ["Hello", "alpha and more"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3);
    assert_eq!(
        completion_prompts(&runtime, &server).len(),
        1,
        "only the original message was ever sent to the model"
    );
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(shown_texts(&view, &visual), ["Hello", "alpha"]);
}

#[gpui::test]
async fn after_switching_to_branch_1_of_2_the_next_message_sends_exactly_that_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta", "gamma"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(branch_labels(&view, &visual)[1], Some("1/2".to_owned()));

    send_message(&view, &mut visual, "Next question");

    let prompts = completion_prompts(&runtime, &server);
    let last = &prompts[2];
    let positions: Vec<usize> = ["Opening question", "alpha", "Next question"]
        .iter()
        .map(|text| {
            last.find(text)
                .unwrap_or_else(|| panic!("{text} missing: {last}"))
        })
        .collect();
    assert!(positions.is_sorted(), "{last}");
    assert!(!last.contains("beta"), "{last}");
    assert_eq!(
        shown_texts(&view, &visual),
        ["Opening question", "alpha", "Next question", "gamma"]
    );
}

#[gpui::test]
async fn a_branch_switch_waits_for_the_write_lock_without_blocking_the_window(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    let (release, holder) = hold_write_lock();

    // `click` would wait for the write, so the click is dispatched without it.
    let previous = bounds_of(&mut visual, leak(previous_selector(1)));
    visual.simulate_click(previous.center(), Modifiers::none());

    assert!(view.read_with(&visual, |view, _| view.sessions_busy()));
    assert_eq!(branch_labels(&view, &visual)[1], Some("2/2".to_owned()));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        branch_labels(&view, visual)[1] == Some("1/2".to_owned())
    });
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn a_branch_switch_that_cannot_be_stored_says_why_in_the_chat(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    {
        let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database opens");
        sessions_store::delete_session(&db, &id).expect("session is deleted");
    }

    click(&mut visual, leak(previous_selector(1)));

    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    let error = chat_error(&view, &visual).expect("the chat says why");
    assert!(error.contains(&id), "{error}");
    assert_eq!(branch_labels(&view, &visual)[1], Some("2/2".to_owned()));
}

#[gpui::test]
async fn copying_a_message_puts_its_stored_text_on_the_clipboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let text = "  exact text\n\twith   spacing \n";
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, text)],
    );

    click(&mut visual, leak(copy_selector(1)));

    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(text));
    click(&mut visual, leak(copy_selector(0)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Question"));
}

#[gpui::test]
async fn editing_while_a_reply_streams_stops_it_and_keeps_the_partial_as_a_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_draft(&view, &mut visual, "Half of an answer");

    open_editor_and_append(&mut visual, 0, " again");
    press_enter(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 4);

    let stored = stored_messages(&id);
    assert_eq!(
        stored[..3],
        [
            (Role::User, "Question".to_owned()),
            (Role::Assistant, "Old answer".to_owned()),
            (Role::Assistant, "Half of an answer".to_owned()),
        ],
        "the partial reply is kept as a sibling of the old one"
    );
    assert_eq!(stored[3], (Role::User, "Question again".to_owned()));
    wait_until(&mut visual, |_| stream.client_left());
    wait_until(&mut visual, |_| stream.following_prompt().is_some());
    let prompt = stream.following_prompt().expect("the edit is asked for");
    assert!(prompt.contains("Question again"), "{prompt}");
    for replaced in ["Old answer", "Half of an answer"] {
        assert!(!prompt.contains(replaced), "{replaced}: {prompt}");
    }
}

#[gpui::test]
async fn retrying_an_earlier_reply_while_another_streams_stops_it_and_asks_for_the_earlier_one(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
    click(&mut visual, leak(retry_row_selector(3)));
    wait_for_draft(&view, &mut visual, "Half of an answer");

    click(&mut visual, leak(retry_row_selector(1)));

    wait_until(&mut visual, |_| stream.following_prompt().is_some());
    let prompt = stream.following_prompt().expect("the retry is asked for");
    assert!(prompt.contains("Question"), "{prompt}");
    for later in ["Answer", "More", "Even more", "Half of an answer"] {
        assert!(!prompt.contains(later), "{later}: {prompt}");
    }
    assert!(stream.client_left(), "the first request was dropped");
    assert!(is_generating(&view, &visual));
    assert_eq!(
        stored_messages(&id).last(),
        Some(&(Role::Assistant, "Half of an answer".to_owned())),
        "the stopped reply is kept"
    );
}

#[gpui::test]
async fn a_failed_retry_of_a_reply_offers_retry_that_asks_for_a_sibling_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("warming up"))
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_replies(&runtime, &server, &["new answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &format!("{}/v1", server.uri()),
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );

    click(&mut visual, leak(retry_row_selector(1)));
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert_eq!(
        shown_texts(&view, &visual),
        ["Question", "Old answer"],
        "the old reply is still shown after the failure"
    );
    assert_eq!(stored_messages(&id).len(), 2);
    assert!(chat_value(&view, &visual, |chat, _| chat.can_retry()));

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Question", "new answer"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(stored_messages(&id).len(), 3);
}

#[gpui::test]
async fn a_refused_edit_leaves_the_typed_text_in_the_editor(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");
    open_editor_and_append(&mut visual, 0, " a story");
    // Another process turns the message into one that cannot be edited, so the edit is refused.
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
        .execute_batch("UPDATE messages SET role = 'summary' WHERE id = 0")
        .expect("the role is changed");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)),
        Some("Tell me a story".to_owned())
    );
    assert_eq!(stored_messages(&id).len(), 2, "nothing was stored");
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);
}

#[gpui::test]
async fn copy_takes_the_text_as_shown_while_edit_starts_from_the_stored_text(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_chat_with(&view, &mut visual, ADA_SLUG);
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );
    assert_eq!(
        shown_texts(&view, &visual),
        ["Good day, Charles. Shall we compute?"]
    );

    click(&mut visual, leak(copy_selector(0)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some("Good day, Charles. Shall we compute?")
    );

    click(&mut visual, leak(edit_selector(0)));
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)),
        Some("Good day, {{user}}. Shall we compute?".to_owned()),
        "the editor holds what is stored, macros included"
    );
    visual.simulate_keystrokes("escape");

    send_message(&view, &mut visual, "Splendid");
    click(&mut visual, leak(retry_row_selector(2)));
    wait_for_idle_chat(&view, &mut visual);
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1].contains("Good day, Charles. Shall we compute?"),
        "{}",
        prompts[1]
    );
    assert!(!prompts[1].contains("{{user}}"), "{}", prompts[1]);
}

/// Opens the app on a stored session holding `messages`, with `config` (pointed at `server`) as
/// both the saved and the launch configuration.
fn open_chat_showing(
    cx: &mut TestAppContext,
    server: &MockServer,
    config: Config,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    let (startup, id) = startup_with_roles(messages);
    let config = Config {
        api_url: Some(mock_backend_url(server)),
        ..config
    };
    adamantine_config::save(&config).expect("config is saved");
    let (view, visual) = open_visual_app_with_config(cx, config, startup);
    (view, visual, id)
}

fn display_rule(pattern: &str, replacement: &str, target: RuleTarget) -> RegexRule {
    RegexRule {
        name: "test rule".to_owned(),
        pattern: pattern.to_owned(),
        replacement: replacement.to_owned(),
        scope: vec![Scope::Display],
        target: vec![target],
        enabled: true,
        compile_error: None,
    }
}

#[gpui::test]
async fn a_display_rule_changes_the_shown_text_but_not_the_stored_text_or_the_next_prompt(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        regex: vec![display_rule("colour", "color", RuleTarget::Assistant)],
        ..Config::default()
    };
    let (view, mut visual, id) = open_chat_showing(
        cx,
        &server,
        config,
        &[(Role::User, "Hi"), (Role::Assistant, "The colour is red")],
    );

    assert_eq!(shown_texts(&view, &visual), ["Hi", "The color is red"]);
    send_message(&view, &mut visual, "Again");

    assert_eq!(
        stored_messages(&id)[1],
        (Role::Assistant, "The colour is red".to_owned())
    );
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("The colour is red"), "{}", prompts[0]);
    assert!(!prompts[0].contains("The color is red"), "{}", prompts[0]);
}

const MARKDOWN_REPLY: &str = "# Title\n\nSome *emphasis* and a [link](https://example.com).\n\n- first item\n- second item\n\n> quoted words\n\n```rust\nfn main() {}\n```";

fn rendered_text(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.rendered_text(index, cx))
}

#[gpui::test]
async fn a_reply_is_rendered_as_markdown(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Show me"), (Role::Assistant, MARKDOWN_REPLY)],
    );
    visual.run_until_parked();

    let rendered = rendered_text(&view, &visual, 1).expect("the reply is rendered");

    for shown in [
        "Title",
        "emphasis",
        "link",
        "first item",
        "second item",
        "quoted words",
        "fn main() {}",
    ] {
        assert!(
            rendered.contains(shown),
            "{shown:?} is missing from {rendered:?}"
        );
    }
    for markup in [
        "# ",
        "*emphasis*",
        "](https://example.com)",
        "- first",
        "> quoted",
        "```",
    ] {
        assert!(
            !rendered.contains(markup),
            "{markup:?} was not rendered in {rendered:?}"
        );
    }
    assert_eq!(
        shown_texts(&view, &visual)[1],
        MARKDOWN_REPLY,
        "the shown text stays the markdown source that Copy takes"
    );
}

/// A tag kept as written wraps like the same characters written as text, where the toolkit
/// would shrink a kept tag to the width of a narrow column.
#[gpui::test]
async fn a_long_tag_kept_as_written_wraps_in_the_narrowest_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let tag = r#"<custom-element data-attribute="a-rather-long-attribute-value">"#;
    let tagged = format!("Before {tag} after");
    let as_text = format!("Before {} after", tag.replace('<', "&lt;"));
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::Assistant, tagged.as_str()),
            (Role::Assistant, as_text.as_str()),
        ],
    );
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let kept = body_text_bounds(&mut visual, 0);
    let written = body_text_bounds(&mut visual, 1);

    assert_eq!(
        rendered_text(&view, &visual, 0),
        rendered_text(&view, &visual, 1)
    );
    assert_near(
        kept.size.height,
        written.size.height.as_f32(),
        "the tag wraps",
    );
}

/// An opening formatting tag the toolkit cannot pair is drawn as written, and wraps as the same
/// text written out does in the narrowest chat.
#[gpui::test]
async fn an_unpaired_formatting_tag_wraps_in_the_narrowest_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let tag = r#"<b data-attribute="a-rather-long-attribute-value-that-goes-on">"#;
    let tagged = format!("Before {tag} after");
    let as_text = format!("Before {} after", tag.replace('<', "&lt;"));
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::Assistant, tagged.as_str()),
            (Role::Assistant, as_text.as_str()),
        ],
    );
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let kept = body_text_bounds(&mut visual, 0);
    let written = body_text_bounds(&mut visual, 1);

    assert_eq!(
        rendered_text(&view, &visual, 0),
        rendered_text(&view, &visual, 1)
    );
    assert_near(
        kept.size.height,
        written.size.height.as_f32(),
        "the tag wraps",
    );
}

#[gpui::test]
async fn a_user_message_is_rendered_as_markdown_too(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "some **bold** words")],
    );
    visual.run_until_parked();

    assert_eq!(
        rendered_text(&view, &visual, 0)
            .as_deref()
            .map(str::trim_end),
        Some("some bold words")
    );
}

#[gpui::test]
async fn a_streaming_reply_is_rendered_as_markdown_as_it_arrives(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![
            phase(&["# Hea"]),
            phase(&["ding\n\nwith **bo", "ld** text"]),
        ],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "# Hea");
    stream.release();
    wait_for_draft(&view, &mut visual, "# Heading\n\nwith **bold** text");
    visual.run_until_parked();

    let rendered = chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
        .expect("the draft is rendered");
    assert!(rendered.contains("Heading"), "{rendered:?}");
    assert!(rendered.contains("with bold text"), "{rendered:?}");
    assert!(!rendered.contains("**"), "{rendered:?}");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_streaming_reply_is_shown_through_the_display_rules(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["the colour red"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        regex: vec![display_rule("colour", "color", RuleTarget::Assistant)],
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "the colour red");
    visual.run_until_parked();

    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
            .as_deref()
            .map(str::trim_end),
        Some("the color red")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_display_rule_added_by_hand_shows_from_the_next_turn(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["the colour red"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config.clone(), startup);
    let edited = Config {
        regex: vec![display_rule("colour", "color", RuleTarget::Assistant)],
        ..config
    };
    adamantine_config::save(&edited).expect("config is saved");

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "the colour red");
    visual.run_until_parked();

    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
            .as_deref()
            .map(str::trim_end),
        Some("the color red")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    let stored = rendered_text(&view, &visual, 1).expect("the reply is rendered");
    assert_eq!(stored.trim_end(), "the color red");
}

const RAW_REPLY: &str = "# Title\n\n- first\n- second  \n\n  indented *line*  \n";

fn raw_text(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.raw_text(index, cx))
}

#[gpui::test]
async fn the_raw_toggle_shows_the_exact_stored_text_and_toggling_back_restores_the_rendered_view(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        regex: vec![display_rule("Title", "Heading", RuleTarget::Assistant)],
        ..Config::default()
    };
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        config,
        &[(Role::User, "Show me"), (Role::Assistant, RAW_REPLY)],
    );
    visual.run_until_parked();
    let rendered_before = rendered_text(&view, &visual, 1).expect("the reply is rendered");
    assert!(rendered_before.contains("Heading"), "{rendered_before:?}");
    assert_eq!(raw_text(&view, &visual, 1), None);
    assert!(rendered(&mut visual, leak(body_selector(1))).is_some());
    assert_eq!(rendered(&mut visual, leak(raw_selector(1))), None);

    click(&mut visual, leak(raw_toggle_selector(1)));

    assert_eq!(
        raw_text(&view, &visual, 1).as_deref(),
        Some(RAW_REPLY),
        "no macros, no rules, no markdown, whitespace kept"
    );
    assert_eq!(
        raw_text(&view, &visual, 0),
        None,
        "only the toggled message"
    );
    assert_eq!(rendered_text(&view, &visual, 1), None);
    assert!(rendered(&mut visual, leak(raw_selector(1))).is_some());
    assert_eq!(rendered(&mut visual, leak(body_selector(1))), None);
    // The field grows to its text a frame after it appears, which moves the buttons under it.
    draw_again(&mut visual);
    click(&mut visual, leak(copy_selector(1)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some(RAW_REPLY.replace("Title", "Heading").as_str()),
        "Copy still takes the shown text"
    );

    click(&mut visual, leak(raw_toggle_selector(1)));
    visual.run_until_parked();

    assert_eq!(raw_text(&view, &visual, 1), None);
    assert_eq!(rendered_text(&view, &visual, 1), Some(rendered_before));
    assert!(rendered(&mut visual, leak(body_selector(1))).is_some());
    assert_eq!(rendered(&mut visual, leak(raw_selector(1))), None);
}

#[gpui::test]
async fn the_raw_view_follows_the_message_to_its_new_row_when_the_branch_changes(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["second *answer*"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[
            (Role::User, "Question"),
            (Role::Assistant, "first *answer*"),
        ],
    );
    click(&mut visual, leak(raw_toggle_selector(1)));
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        raw_text(&view, &visual, 1),
        None,
        "the new reply was not toggled"
    );
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(
        raw_text(&view, &visual, 1).as_deref(),
        Some("first *answer*"),
        "the message that was toggled is still raw when it comes back"
    );
}

fn reasoning_config() -> Config {
    Config {
        reasoning_preset: Some(DEEPSEEK_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    }
}

fn reasoning_open(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> bool {
    chat_value(view, visual, |chat, _| chat.is_reasoning_open(index))
}

const THINKING_REPLY: &str = "<think>\nplan the answer\n</think>\n\nThe **answer**.";

#[gpui::test]
async fn a_stored_reasoning_is_collapsed_above_the_reply_and_expands(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );
    visual.run_until_parked();

    let message = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert_eq!(message.reasoning.as_deref(), Some("plan the answer"));
    assert_eq!(message.text, "The **answer**.");
    assert_eq!(message.stored_text, THINKING_REPLY);
    assert!(!reasoning_open(&view, &visual, 1), "collapsed by default");
    let toggle = rendered(&mut visual, leak(reasoning_toggle_selector(1)))
        .expect("the reasoning is offered");
    let reply = rendered(&mut visual, leak(body_selector(1))).expect("the reply renders");
    assert!(
        toggle.origin.y < reply.origin.y,
        "the reasoning sits above the reply"
    );
    assert_eq!(
        rendered(&mut visual, leak(reasoning_body_selector(1))),
        None,
        "its text is hidden"
    );
    assert_eq!(
        rendered(&mut visual, leak(reasoning_toggle_selector(0))),
        None,
        "a message without reasoning offers none"
    );

    click(&mut visual, leak(reasoning_toggle_selector(1)));

    assert!(reasoning_open(&view, &visual, 1));
    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());

    click(&mut visual, leak(reasoning_toggle_selector(1)));

    assert!(!reasoning_open(&view, &visual, 1));
    assert_eq!(
        rendered(&mut visual, leak(reasoning_body_selector(1))),
        None
    );
}

/// Whether the toggle over the reasoning of row `index` is drawn with the chevron that points up
/// and with the one that points down.
fn thought_chevrons(visual: &mut VisualTestContext, index: usize) -> (bool, bool) {
    let [up, down] = [true, false]
        .map(|open| rendered(visual, leak(thought_chevron_selector(index, open))).is_some());
    (up, down)
}

#[gpui::test]
async fn the_thought_toggle_sits_under_the_name_and_opens_onto_ruled_thinking(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );
    visual.run_until_parked();
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let [_, name, _] = header_bounds(&mut visual, 1);
    let toggle = bounds_of(&mut visual, leak(reasoning_toggle_selector(1)));
    let brain = bounds_of(&mut visual, leak(thought_brain_selector(1)));

    assert_near(
        toggle.left() - name.left(),
        0.,
        "the toggle starts the column",
    );
    assert_near(toggle.top() - name.bottom(), 4., "header to toggle");
    assert_near(toggle.size.height, 18., "no padding around 13 px text");
    assert!(toggle.size.width < chat.size.width / 2., "{toggle:?}");
    assert_near(brain.left() - toggle.left(), 0., "the brain leads");
    assert_eq!(brain.size, size(px(14.), px(14.)));
    assert_eq!(thought_chevrons(&mut visual, 1), (false, true));
    assert_near(
        body_text_bounds(&mut visual, 1).top() - toggle.bottom(),
        4.,
        "toggle to text",
    );

    click(&mut visual, leak(reasoning_toggle_selector(1)));

    assert_eq!(thought_chevrons(&mut visual, 1), (true, false));
    let thinking = bounds_of(&mut visual, leak(reasoning_body_selector(1)));
    assert_near(
        thinking.left() - name.left(),
        0.,
        "the rule starts the column",
    );
    assert_near(
        chat.right() - thinking.right(),
        20.,
        "the block fills the column",
    );
    assert_near(thinking.top() - toggle.bottom(), 4., "toggle to thinking");
    assert_near(thinking.size.height, 26., "one line of 13 px, padded by 4");
    assert_near(
        body_text_bounds(&mut visual, 1).top() - thinking.bottom(),
        4.,
        "thinking to text",
    );
}

fn reasoning_label(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.reasoning_label(index))
}

#[gpui::test]
async fn a_reply_that_thought_in_this_run_says_for_how_long(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["plan"]), phase(&["\n</think>\n\n", "Done."])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, id) = startup_with_roles(&[]);
    let started = Instant::now();
    let elapsed_seconds = Arc::new(AtomicU64::new(0));
    let read_elapsed = elapsed_seconds.clone();
    cx.update(|cx| {
        cx.set_global(TestClock(Arc::new(move || {
            started + Duration::from_secs(read_elapsed.load(Ordering::SeqCst))
        })));
    });
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.reasoning().contains("plan"))
    });
    visual.run_until_parked();
    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thinking"),
        "the reasoning block is still open"
    );

    elapsed_seconds.store(7, Ordering::SeqCst);
    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });
    visual.run_until_parked();
    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought for 7s")
    );
    // Later fragments do not lengthen the thinking.
    elapsed_seconds.store(90, Ordering::SeqCst);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
    visual.run_until_parked();

    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought for 7s"),
        "the stored reply keeps the duration"
    );
    assert_eq!(reasoning_label(&view, &visual, 0), None);
}

fn switch_show_thinking(visual: &mut VisualTestContext) {
    open_settings(visual);
    click(visual, SHOW_THINKING_SELECTOR);
    keys(visual, "escape");
}

#[gpui::test]
async fn show_thinking_by_default_is_off_and_sets_whether_reasoning_starts_open(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[
            (Role::User, "Why?"),
            (Role::Assistant, THINKING_REPLY),
            (Role::User, "And then?"),
            (Role::Assistant, THINKING_REPLY),
        ],
    );
    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought"),
        "no duration was recorded for this stored reply"
    );
    assert!(!reasoning_open(&view, &visual, 1));
    open_settings(&mut visual);
    let settings = settings_modal(&view, &visual);
    assert!(!settings.read_with(&visual, |s, _| s.shows_thinking()));

    click(&mut visual, SHOW_THINKING_SELECTOR);

    assert!(settings.read_with(&visual, |s, _| s.shows_thinking()));
    assert!(saved_config().messages.show_thinking);
    keys(&mut visual, "escape");
    assert!(reasoning_open(&view, &visual, 1));
    assert!(rendered(&mut visual, leak(reasoning_body_selector(3))).is_some());

    click(&mut visual, leak(reasoning_toggle_selector(1)));
    assert!(!reasoning_open(&view, &visual, 1));
    assert!(
        reasoning_open(&view, &visual, 3),
        "each block has its own toggle"
    );

    switch_show_thinking(&mut visual);
    assert!(!saved_config().messages.show_thinking);
    assert!(!reasoning_open(&view, &visual, 1));
    assert!(!reasoning_open(&view, &visual, 3));
    click(&mut visual, leak(reasoning_toggle_selector(3)));
    switch_show_thinking(&mut visual);
    assert!(
        !reasoning_open(&view, &visual, 1),
        "a block the user closed stays closed"
    );
    assert!(reasoning_open(&view, &visual, 3));
}

#[gpui::test]
async fn with_show_thinking_saved_the_streaming_reasoning_starts_open_and_a_recorded_duration_shows(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["plan"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        messages: MessagesConfig {
            show_thinking: true,
        },
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let dir = adamantine_config::data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let mut db = Database::open(&dir.join("data.db"), None).expect("the database opens");
    let mut session = sessions_store::open_session(&db, &id).expect("session opens");
    let question = session.tree.push(
        None,
        adamantine_core::session::Message::new(Role::User, "Before".to_owned()),
    );
    session.tree.push(
        Some(question),
        adamantine_core::session::Message::new(Role::Assistant, THINKING_REPLY.to_owned())
            .with_thought_seconds(Some(42)),
    );
    db.save_session(&id, &session).expect("session is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought for 42s")
    );
    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.reasoning().contains("plan"))
    });
    visual.run_until_parked();

    assert!(rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR).is_some());
    click(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR);
    assert_eq!(rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR), None);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_focused_reasoning_toggle_is_still_focused_once_the_reply_is_stored(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["<think>plan</think>Done"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Done");
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    keys(&mut visual, "tab");

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();
    activate_focused(&mut visual);

    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());
}

#[gpui::test]
async fn the_raw_view_of_a_reply_with_reasoning_shows_the_thinking_markers(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );

    click(&mut visual, leak(raw_toggle_selector(1)));

    assert_eq!(raw_text(&view, &visual, 1).as_deref(), Some(THINKING_REPLY));
}

#[gpui::test]
async fn without_a_reasoning_preset_the_thinking_markers_stay_in_the_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );

    assert_eq!(shown_texts(&view, &visual)[1], THINKING_REPLY);
    assert_eq!(
        rendered(&mut visual, leak(reasoning_toggle_selector(1))),
        None
    );
}

#[gpui::test]
async fn reasoning_off_renders_thinking_tags_literally(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        reasoning_preset: Some(OFF_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    };
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        config,
        &[
            (Role::Assistant, "<think>a</think>b"),
            (
                Role::Assistant,
                r#"first<br>second <sample data="**x** &amp;">*emphasis*</sample>"#,
            ),
        ],
    );
    visual.run_until_parked();

    assert_eq!(
        rendered_text(&view, &visual, 0)
            .as_deref()
            .map(str::trim_end),
        Some("<think>a</think>b")
    );
    assert_eq!(
        rendered_text(&view, &visual, 1)
            .as_deref()
            .map(str::trim_end),
        Some("first\nsecond <sample data=\"**x** &amp;\">emphasis</sample>")
    );
}

#[gpui::test]
async fn reasoning_off_renders_multiline_thinking_tags_literally(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        reasoning_preset: Some(OFF_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    };
    let replies = [
        "<think>\nfoo\n</think>\n\nreply",
        "<think>\nline1\n\nline2\n</think>\n\nreply",
        "<script>\nconst value = 1;\n</script>",
        "<style>\np { color: red; }\n</style>",
    ];
    let messages = [
        (Role::Assistant, replies[0]),
        (Role::Assistant, replies[1]),
        (Role::Assistant, replies[2]),
        (Role::Assistant, replies[3]),
        (Role::Assistant, "<b>\nnative HTML\n</b>"),
    ];
    let (view, visual, _) = open_chat_showing(cx, &server, config, &messages);
    visual.run_until_parked();

    for (index, source) in replies.iter().enumerate() {
        let actual = rendered_text(&view, &visual, index).expect("the reply is rendered");
        // GPUI's rendered text uses one newline for each inter-block gap.
        assert_eq!(actual.trim_end_matches('\n'), source.replace("\n\n", "\n"));
    }
    assert_eq!(
        rendered_text(&view, &visual, replies.len())
            .as_deref()
            .map(str::trim_end),
        Some("native HTML")
    );
}

#[gpui::test]
async fn reasoning_streams_into_a_collapsed_section_above_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![
            phase(&["plan", " the answer"]),
            phase(&["\n</think>\n\n", "Done."]),
        ],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| {
            chat.reasoning().contains("plan the answer")
        })
    });
    visual.run_until_parked();

    let toggle = rendered(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR)
        .expect("the reasoning is offered while it streams");
    assert_eq!(
        rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR),
        None,
        "collapsed by default"
    );
    click(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR);
    assert!(rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR).is_some());
    let reply = rendered(&mut visual, DRAFT_BODY_SELECTOR).expect("the draft text");
    let expanded = rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR).expect("the reasoning");
    assert!(toggle.origin.y < expanded.origin.y && expanded.origin.y < reply.origin.y);

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id)[1],
        (
            Role::Assistant,
            "<think>\nplan the answer\n</think>\n\nDone.".to_owned()
        )
    );
    let message = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert_eq!(message.reasoning.as_deref(), Some("plan the answer"));
    assert_eq!(message.text, "Done.");
    assert!(!reasoning_open(&view, &visual, 1));
}

#[gpui::test]
async fn single_line_breaks_stay_visible_and_code_blocks_are_left_as_written(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let stored = "first line\nsecond line\n\nnew paragraph\n```\ncode a\ncode b\n```";
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "one\ntwo"), (Role::Assistant, stored)],
    );
    visual.run_until_parked();

    assert_eq!(
        rendered_text(&view, &visual, 0)
            .as_deref()
            .map(str::trim_end),
        Some("one\ntwo")
    );
    let reply = rendered_text(&view, &visual, 1).expect("the reply is rendered");
    assert!(reply.contains("first line\nsecond line"), "{reply:?}");
    assert!(reply.contains("code a\ncode b"), "{reply:?}");
    assert_eq!(
        shown_texts(&view, &visual)[1],
        stored,
        "Copy and Raw keep the text as written"
    );
}

#[gpui::test]
async fn a_streaming_reply_keeps_its_single_line_breaks(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["one\n", "two\nthree"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "one\ntwo\nthree");
    visual.run_until_parked();

    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
            .as_deref()
            .map(str::trim_end),
        Some("one\ntwo\nthree")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// Clicks the first characters of the rendered message `index`, where a message that is only a
/// link has its link text.
fn click_start_of_message(visual: &mut VisualTestContext, index: usize) {
    let body = rendered(visual, leak(body_selector(index))).expect("the message renders");
    visual.simulate_click(body.origin + point(px(4.), px(6.)), Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
async fn a_click_opens_a_web_link_and_never_a_file_link(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[
            (Role::User, "[local](file:///etc/passwd)"),
            (Role::Assistant, "[script](javascript:alert(1))"),
            (Role::User, "[share](smb://host/share)"),
            (Role::Assistant, "[site](https://example.com/page)"),
        ],
    );
    visual.run_until_parked();
    assert_eq!(visual.opened_url(), None, "nothing opens without a click");

    for refused in 0..3 {
        click_start_of_message(&mut visual, refused);
        assert_eq!(visual.opened_url(), None, "message {refused}");
    }

    click_start_of_message(&mut visual, 3);

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/page")
    );
}

#[gpui::test]
async fn a_streaming_reply_is_shown_the_way_it_will_be_once_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["plan", " it"]), phase(&["\n</think>\n\n", "Done."])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        regex: vec![display_rule(
            r"(?s)<think>.*?</think>\s*",
            "",
            RuleTarget::Assistant,
        )],
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| {
            chat.reasoning().contains("plan it")
        })
    });
    visual.run_until_parked();
    assert_eq!(
        rendered(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR),
        None,
        "the rule hides the thinking while it streams"
    );

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });
    visual.run_until_parked();
    let streaming = chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx));
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    let settled = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert_eq!(settled.reasoning, None);
    assert_eq!(settled.text, "Done.");
    assert_eq!(streaming.as_deref().map(str::trim_end), Some("Done."));
    assert_eq!(
        stored_messages(&id)[1].1,
        "<think>\nplan it\n</think>\n\nDone.",
        "the rule never touched what is stored"
    );
}

#[gpui::test]
async fn a_streaming_reply_has_the_names_filled_in_like_a_stored_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Hi {{user}}", ", I am {{char}}"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_chat_with(&view, &mut visual, ADA_SLUG);
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );

    type_message(&mut visual, "Who are you?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Hi {{user}}, I am {{char}}");
    visual.run_until_parked();

    let streaming = chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx));
    assert_eq!(
        streaming.as_deref().map(str::trim_end),
        Some("Hi Charles, I am Ada Lovelace")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual).last().map(String::as_str),
        Some("Hi Charles, I am Ada Lovelace")
    );
}

#[gpui::test]
async fn a_message_being_sent_is_shown_with_the_display_rules_applied(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Noted"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        regex: vec![display_rule("colour", "color", RuleTarget::User)],
        ..Config::default()
    };
    let (view, mut visual, id) = open_chat_configured(cx, config, &stream.api_url, &[]);

    type_message(&mut visual, "My colour is red");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Noted");

    assert_eq!(shown_texts(&view, &visual), ["My color is red"]);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "My colour is red".to_owned())
    );
}

fn chat_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.note().map(str::to_owned))
}

fn highlighted_command(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<&'static str> {
    chat_value(view, visual, |chat, _| chat.highlighted_command())
}

/// Pastes `text` into the composer and presses Enter. Typing a leading slash a letter at a time
/// would complete the command name on Enter rather than run it.
fn submit(visual: &mut VisualTestContext, text: &str) {
    paste_into_composer(visual, text);
    press_enter(visual);
    settle_stored_work(visual);
}

#[gpui::test]
async fn slash_clear_opens_a_new_blank_chat_and_clears_the_composer(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/clear");

    let stored = stored_sessions();
    assert_eq!(stored.len(), 2);
    let created = stored.iter().find(|s| s.id != id).expect("a new session");
    assert_eq!(open_id(&view, &visual), Some(created.id.clone()));
    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(chat_note(&view, &visual), None);
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn slash_retry_adds_a_reply_branch(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");

    submit(&mut visual, "/retry");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3, "the first reply is kept");
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_retry_without_a_reply_says_so(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/retry");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no reply to retry.")
    );
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn a_command_that_is_not_available_yet_says_so_and_sends_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/system");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/system is not available yet")
    );
    assert!(rendered(&mut visual, COMMAND_NOTE_SELECTOR).is_some());

    submit(&mut visual, "/lore");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/worldbook is not available yet"),
        "an alias names its command"
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(stored_messages(&id), Vec::new());
    assert!(
        completion_prompts(&runtime, &server).is_empty(),
        "nothing was requested"
    );
    assert!(stored_sessions().len() == 1);
}

#[gpui::test]
async fn continue_without_an_assistant_reply_explains_why(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &format!("{}/v1", server.uri()),
        &[(Role::User, "Hello")],
    );

    submit(&mut visual, "/continue");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no assistant reply to continue.")
    );
    assert!(rendered(&mut visual, COMMAND_NOTE_SELECTOR).is_some());
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn an_unknown_command_is_refused_and_its_text_kept(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/frobnicate now");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown command /frobnicate")
    );
    assert_eq!(composer_text(&view, &visual), "/frobnicate now");
    assert_eq!(stored_messages(&id), Vec::new());
    assert!(completion_prompts(&runtime, &server).is_empty());

    visual.simulate_input("!");
    visual.run_until_parked();
    assert_eq!(chat_note(&view, &visual), None, "typing dismisses the note");
}

#[gpui::test]
async fn a_double_slash_sends_a_message_that_starts_with_a_slash(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "//new");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_messages(&id)[0], (Role::User, "/new".to_owned()));
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);
    assert_eq!(stored_sessions().len(), 1, "no new chat was opened");
}

#[gpui::test]
async fn typing_a_slash_lists_every_command_and_each_letter_narrows_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    paste_into_composer(&mut visual, "/b");
    visual.simulate_keystrokes("backspace");
    visual.run_until_parked();
    assert_eq!(composer_text(&view, &visual), "/");
    let all: Vec<&str> = COMMANDS.iter().map(|command| command.name).collect();
    let mut listed = drawer_commands(&view, &visual);
    listed.sort_unstable();
    let mut expected = all.clone();
    expected.sort_unstable();
    assert_eq!(listed, expected);
    assert!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR).is_some());
    assert!(rendered(&mut visual, leak(drawer_row_selector("/branch"))).is_some());

    visual.simulate_input("b");
    visual.run_until_parked();
    assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/branch"));
    assert!(drawer_commands(&view, &visual).len() < all.len());

    visual.simulate_input("x");
    visual.run_until_parked();
    assert!(drawer_commands(&view, &visual).is_empty());
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);
}

#[gpui::test]
async fn suggestions_match_aliases_too(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    paste_into_composer(&mut visual, "/ex");

    assert_eq!(drawer_commands(&view, &visual)[..2], ["/quit", "/export"]);
}

#[gpui::test]
async fn with_send_with_enter_off_enter_adds_a_line_and_shift_enter_sends(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_sending_with_shift_enter(cx, &server);
    type_message(&mut visual, "first line");

    press_enter(&mut visual);
    visual.run_until_parked();
    type_text(&mut visual, "second line");
    assert_eq!(composer_text(&view, &visual), "first line\nsecond line");
    assert_eq!(stored_messages(&id), Vec::new(), "Enter does not send");

    press_shift_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "first line\nsecond line".to_owned()),
        "Shift+Enter sends without adding a line of its own"
    );
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn with_send_with_enter_off_the_primary_modifier_and_enter_still_send(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_sending_with_shift_enter(cx, &server);
    type_message(&mut visual, "hi");

    keys(&mut visual, primary_enter());
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(stored_messages(&id)[0], (Role::User, "hi".to_owned()));
}

#[gpui::test]
async fn with_send_with_enter_off_shift_enter_completes_a_command_and_then_runs_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat_sending_with_shift_enter(cx, &server);
    paste_into_composer(&mut visual, "/cle");

    press_shift_enter(&mut visual);
    assert_eq!(composer_text(&view, &visual), "/clear");
    assert_eq!(stored_sessions().len(), 1);

    press_shift_enter(&mut visual);
    assert_eq!(stored_sessions().len(), 2);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn up_down_and_tab_choose_and_complete_a_suggestion(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    paste_into_composer(&mut visual, "/ne");
    assert_eq!(highlighted_command(&view, &visual), Some("/new"));

    visual.simulate_keystrokes("down");
    assert_eq!(highlighted_command(&view, &visual), Some("/next"));
    visual.simulate_keystrokes("up");
    assert_eq!(highlighted_command(&view, &visual), Some("/new"));
    visual.simulate_keystrokes("down");
    visual.simulate_keystrokes("tab");

    assert_eq!(composer_text(&view, &visual), "/next");
    assert_eq!(highlighted_command(&view, &visual), Some("/next"));
}

#[gpui::test]
async fn enter_completes_a_partial_name_and_runs_a_complete_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    paste_into_composer(&mut visual, "/cle");

    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(
        composer_text(&view, &visual),
        "/clear",
        "Enter only completes"
    );
    assert_eq!(stored_sessions().len(), 1);

    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(
        stored_sessions().len(),
        2,
        "Enter on a complete name runs it"
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(drawer_commands(&view, &visual).is_empty());
}

#[gpui::test]
async fn escape_closes_the_suggestions_and_enter_then_submits_the_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    paste_into_composer(&mut visual, "/ne");

    visual.simulate_keystrokes("escape");
    assert!(drawer_commands(&view, &visual).is_empty());
    assert_eq!(composer_text(&view, &visual), "/ne");

    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown command /ne")
    );
}

/// Puts `text` into the focused composer in one step, as a paste does.
fn paste_into_composer(visual: &mut VisualTestContext, text: &str) {
    focus_composer(visual);
    visual.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    visual.simulate_keystrokes(PASTE_KEYS);
    visual.run_until_parked();
}

/// Opens a new, empty chat, as `/clear` does.
fn new_blank_chat(visual: &mut VisualTestContext) {
    submit(visual, "/clear");
}

const PASTE_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-v"
} else {
    "ctrl-v"
};

#[gpui::test]
async fn slash_sidebar_hides_and_shows_the_sidebar(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    paste_into_composer(&mut visual, "/sidebar");
    press_enter(&mut visual);
    visual.run_until_parked();

    assert!(view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    assert!(saved_config().window.sidebar_collapsed);

    paste_into_composer(&mut visual, "/sidebar");
    press_enter(&mut visual);
    visual.run_until_parked();

    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    assert!(!saved_config().window.sidebar_collapsed);
}

#[gpui::test]
async fn slash_composer_focuses_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.run_until_parked();
    assert!(!composer_focused(&view, &mut visual));
    let command = adamantine_core::commands::find("/composer").expect("a command");

    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.run_command(command, window, cx));
    });
    visual.run_until_parked();

    assert!(composer_focused(&view, &mut visual));
    assert_eq!(chat_note(&view, &visual), None);
}

/// Presses and releases Enter on the focused element, as a click on a button needs both.
fn activate_focused(visual: &mut VisualTestContext) {
    press_enter(visual);
    visual.simulate_event(KeyUpEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: "enter".to_owned(),
            key_char: None,
        },
    });
    settle_stored_work(visual);
}

fn branch_controls_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).branch_controls_focused(window))
}

#[gpui::test]
async fn slash_branch_focuses_the_branch_controls_and_enter_moves_to_the_other_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);

    submit(&mut visual, "/branch");

    assert!(branch_controls_focused(&view, &mut visual));
    assert!(rendered(&mut visual, leak(shown_actions_selector(1))).is_some());
    assert_eq!(chat_note(&view, &visual), None);
    activate_focused(&mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);
}

#[gpui::test]
async fn slash_branch_without_branches_says_so(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );

    submit(&mut visual, "/branch");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There are no branches here.")
    );
    assert!(!branch_controls_focused(&view, &mut visual));
}

#[gpui::test]
async fn slash_config_opens_the_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    submit(&mut visual, "/config");

    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
}

#[gpui::test]
async fn slash_character_and_slash_persona_open_their_chip_menus_to_choose_from(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    submit(&mut visual, "/character");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    type_into_focus(&mut visual, "bob");
    activate_focused(&mut visual);

    assert_eq!(stored_roles(&id).0.as_deref(), Some("bob-builder"));
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert_eq!(composer_text(&view, &visual), "");

    submit(&mut visual, "/me");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Persona));
    type_into_focus(&mut visual, "char");
    activate_focused(&mut visual);

    assert_eq!(stored_roles(&id).1.as_deref(), Some("charles"));
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));

    submit(&mut visual, "/persona");
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));
}

#[gpui::test]
async fn slash_quit_closes_the_window_and_saves_the_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    view.update(&mut visual, |view, cx| view.toggle_sidebar(cx));
    assert!(cx.update(|cx| !cx.windows().is_empty()));

    submit(&mut visual, "/quit");

    // The window closes once the backup taken on closing is written, on the tokio runtime.
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert!(saved_config().window.sidebar_collapsed);
}

#[gpui::test]
async fn a_quit_signal_closes_through_the_app_view_without_asking_about_a_draft(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    edit_from_list(&mut visual, creative);
    type_into_focus(&mut visual, "!");
    view.update(&mut visual, |view, cx| view.toggle_sidebar(cx));

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, ControlFlow::Continue(()));
    // The window closes once the backup taken on closing is written, on the tokio runtime. The
    // test platform's quit does nothing, so only the app view's own way out closes it.
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert!(saved_config().window.sidebar_collapsed);
    assert_eq!(stored_preset(creative).name, "Creative");
}

#[gpui::test]
async fn a_quit_signal_for_a_window_that_is_gone_ends_the_watch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view, visual) = open_visual_app(cx, Config::default());
    close_app(window, view, visual, cx);

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, ControlFlow::Break(()));
}

const NEW_PASSKEY: &str = "an entirely different passkey";

fn unlock_with_typed_passkey(view: &Entity<AppView>, visual: &mut VisualTestContext, typed: &str) {
    visual.simulate_input(typed);
    visual.simulate_keystrokes("enter");
    wait_until(visual, |visual| is_idle(view, visual));
}

fn passkey_form(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<adamantine_gui::passkey_dialog::PasskeyDialog> {
    view.read_with(visual, |view, _| {
        view.passkey_dialog()
            .cloned()
            .expect("the passkey dialog is open")
    })
}

fn passkey_dialog_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    passkey_form(view, visual).read_with(visual, |form, _| form.error().map(str::to_owned))
}

/// Opens the dialog with `/passkey` and types the three entries into it, without submitting.
fn fill_passkey_dialog(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    current: &str,
    new: &str,
    confirmation: &str,
) {
    submit(visual, "/passkey");
    assert!(dialog_open(visual), "the dialog is open");
    assert!(rendered(visual, PASSKEY_DIALOG_SELECTOR).is_some());
    type_passkey_entries(view, visual, current, new, confirmation);
}

/// Types the three entries into the form on screen, whose first field has the focus.
fn type_passkey_entries(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    current: &str,
    new: &str,
    confirmation: &str,
) {
    let form = passkey_form(view, visual);
    type_into_focus(visual, current);
    for (handle, text) in [
        (form.read_with(visual, |form, cx| form.new_focus(cx)), new),
        (
            form.read_with(visual, |form, cx| form.confirmation_focus(cx)),
            confirmation,
        ),
    ] {
        visual.update(|window, cx| window.focus(&handle, cx));
        type_into_focus(visual, text);
    }
}

fn type_into_focus(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_input(text);
    visual.run_until_parked();
}

/// Presses "Change passkey" and waits until the dialog has closed or refused.
fn submit_passkey_dialog(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let form = passkey_form(view, visual);
    click(visual, CHANGE_PASSKEY_SELECTOR);
    wait_until(visual, |visual| {
        view.read_with(visual, |view, _| view.passkey_dialog().is_none())
            || !form.read_with(visual, |form, _| form.is_busy())
    });
}

#[cfg(unix)]
#[gpui::test]
async fn a_passkey_change_waits_for_a_count_that_is_still_reading_and_the_chat_says_why(
    cx: &mut TestAppContext,
) {
    /// Long enough for an unheld change, which takes well under a second here, to have taken its
    /// backup point.
    const HELD_FOR: Duration = Duration::from_secs(3);
    let data_dir = isolated_data_dir();
    let (window, view) = open_app_with(cx, Config::default(), encrypted_dir_startup());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    submit(&mut visual, "/clear");
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count > 0)
    });

    // A count reads the config file before it opens the database, so holding that read holds
    // the count.
    let config_path = adamantine_config::config_path();
    adamantine_config::save(&Config::default()).expect("the config is written");
    let config = std::fs::read(&config_path).expect("the config reads");
    let mut held_read = HeldFile::new(config_path.clone());
    type_message(&mut visual, "hello");
    wait_until(&mut visual, |visual| {
        visual.executor().advance_clock(COUNT_PAUSE);
        held_read.has_reader()
    });
    // Whatever reads the config from here on gets a file; the count keeps the FIFO.
    let replacement = data_dir.path().join("config.toml.next");
    std::fs::write(&replacement, &config).expect("the config is rewritten");
    std::fs::rename(&replacement, &config_path).expect("the config is back");
    keys(&mut visual, "ctrl-a backspace");

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    let form = passkey_form(&view, &visual);
    click(&mut visual, CHANGE_PASSKEY_SELECTOR);
    let started = std::time::Instant::now();
    while started.elapsed() < HELD_FOR {
        visual.run_until_parked();
        std::thread::sleep(WAIT_STEP);
    }

    assert!(form.read_with(&visual, |form, _| form.is_busy()));
    assert!(
        !data_dir.path().join("backups").exists(),
        "the change has not started"
    );
    let changing = chat_value(&view, &visual, |chat, _| {
        chat.unavailable().map(str::to_owned)
    });
    assert_eq!(changing.as_deref(), Some("The passkey is being changed."));

    held_read.release();
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.passkey_dialog().is_none())
    });
    assert!(data_dir.path().join("backups").exists());
    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat
            .unavailable()
            .map(str::to_owned)),
        None
    );
    close_app(window, view, visual, cx);
    assert!(adamantine_app::data_dir::unlock(data_dir.path(), passkey(NEW_PASSKEY)).is_ok());
}

#[gpui::test]
async fn changing_the_passkey_from_the_dialog_is_what_the_next_launch_asks_for(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app_with(cx, Config::default(), encrypted_dir_startup());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    assert!(showing_layout(&view, &visual));

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert!(!dialog_open(&mut visual), "the dialog closes");
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    close_app(window, view, visual, cx);

    let (view, mut visual) = relaunch(cx);
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    assert_eq!(
        unlock_error(&view, &visual).as_deref(),
        Some(WRONG_PASSKEY_MESSAGE),
        "the old passkey is refused"
    );
    unlock_with_typed_passkey(&view, &mut visual, NEW_PASSKEY);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
}

#[gpui::test]
async fn a_passkey_change_takes_a_backup_point_first_even_with_automatic_backups_off(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    adamantine_config::save(&automatic_backups_off()).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, saved_config(), startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    assert_eq!(indexed_points_newest_first().len(), 1);
    let keys = view.read_with(&visual, |view, _| view.keys().cloned().expect("unlocked"));
    let verified = adamantine_backup::verify::verify_chain(
        &adamantine_config::data_dir(),
        Some(&keys),
        None,
        true,
    )
    .expect("the backup index opens with the new keys");
    assert!(verified.errors.is_empty(), "{:?}", verified.errors);
}

#[gpui::test]
async fn an_unreadable_config_refuses_the_passkey_change_and_keeps_what_was_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is written");
    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);

    submit_passkey_dialog(&view, &mut visual);

    let error = passkey_dialog_error(&view, &visual).expect("the failure is reported");
    assert!(error.contains("config.toml"), "{error}");
    std::fs::remove_file(adamantine_config::config_path()).expect("config is removed");
    submit_passkey_dialog(&view, &mut visual);
    assert!(
        view.read_with(&visual, |view, _| view.passkey_dialog().is_none()),
        "the entries typed before change the passkey"
    );
}

#[gpui::test]
async fn a_failed_backup_aborts_the_passkey_change_with_a_report_in_the_dialog(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    // A file where the backups directory belongs makes the backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("file is written");

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    let error = passkey_dialog_error(&view, &visual).expect("the failure is reported");
    assert!(
        error.starts_with(
            "The backup taken before changing the passkey failed, so nothing was changed: "
        ),
        "{error}"
    );
    assert!(dialog_open(&mut visual), "the dialog stays open");
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
    click(&mut visual, CANCEL_PASSKEY_SELECTOR);
    drop(visual);
    drop(view);
    cx.update(|_| ());
    assert!(
        adamantine_app::data_dir::unlock(&adamantine_config::data_dir(), passkey(PASSKEY)).is_ok(),
        "the old passkey still unlocks"
    );
}

#[gpui::test]
async fn closing_the_window_after_a_chat_takes_a_backup_that_verifies_with_the_keys(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_chatting(cx, &format!("{}/v1", server.uri()), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    new_blank_chat(&mut visual);
    send_message(&view, &mut visual, "Keep this safe");
    let keys = view
        .read_with(&visual, |view, _| view.keys().cloned())
        .expect("the directory is unlocked");
    let data_dir = adamantine_config::data_dir();
    let index = data_dir.join("backups").join("index.json");
    assert!(!index.exists(), "no backup is taken while the chat is open");

    let closed_at_once = visual.simulate_close();

    assert!(
        !closed_at_once,
        "the window stays open until the backup is written"
    );
    wait_until(&mut visual, |_| index.exists());
    let verified = adamantine_backup::verify::verify_chain(&data_dir, Some(&keys), None, true)
        .expect("the backup index opens with the keys");
    assert_eq!(verified.checked_count, 1);
    assert!(verified.errors.is_empty(), "{:?}", verified.errors);
}

#[gpui::test]
async fn a_backup_that_fails_on_closing_is_reported_and_the_next_close_goes_through(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_chatting(cx, &format!("{}/v1", server.uri()), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    new_blank_chat(&mut visual);
    send_message(&view, &mut visual, "Keep this safe");
    // A file where the backups directory belongs makes the snapshot fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("file is written");

    assert!(!visual.simulate_close());
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    assert_eq!(toast_count(&mut visual), 0);
    assert_report_text(
        &feedback,
        "The backup taken on closing failed",
        &[
            "backups",
            "Close the window again to quit without a backup.",
        ],
    );
    assert!(
        visual.simulate_close(),
        "asking again closes without a backup"
    );
}

#[gpui::test]
async fn the_chat_keeps_working_with_the_new_keys_after_the_passkey_changes(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_chatting(cx, &format!("{}/v1", server.uri()), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    new_blank_chat(&mut visual);
    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));

    send_message(&view, &mut visual, "After the change");

    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "After the change".to_owned()),
            (Role::Assistant, "ok".to_owned())
        ]
    );
    let id = open_id(&view, &visual).expect("a session is open");
    drop(visual);
    drop(view);
    cx.update(|_| ());
    let (db, _keys) =
        adamantine_app::data_dir::unlock(&adamantine_config::data_dir(), passkey(NEW_PASSKEY))
            .expect("the new passkey unlocks");
    let stored = sessions_store::open_session(&db.database, &id).expect("the session opens");
    assert_eq!(
        stored.tree.nodes().len(),
        2,
        "both messages are stored under the new key"
    );
}

#[gpui::test]
async fn a_wrong_current_passkey_or_mismatched_confirmation_is_refused_in_the_dialog(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);

    fill_passkey_dialog(
        &view,
        &mut visual,
        "not the passkey",
        NEW_PASSKEY,
        NEW_PASSKEY,
    );
    submit_passkey_dialog(&view, &mut visual);
    assert_eq!(
        passkey_dialog_error(&view, &visual).as_deref(),
        Some("The current passkey is wrong")
    );
    assert!(dialog_open(&mut visual), "the dialog stays open");
    assert!(rendered(&mut visual, PASSKEY_DIALOG_ERROR_SELECTOR).is_some());

    let form = passkey_form(&view, &visual);
    for (handle, text) in [
        (
            form.read_with(&visual, |form, cx| form.current_focus(cx)),
            PASSKEY,
        ),
        (
            form.read_with(&visual, |form, cx| form.new_focus(cx)),
            NEW_PASSKEY,
        ),
        (
            form.read_with(&visual, |form, cx| form.confirmation_focus(cx)),
            "different",
        ),
    ] {
        visual.update(|window, cx| window.focus(&handle, cx));
        type_into_focus(&mut visual, text);
    }
    click(&mut visual, CHANGE_PASSKEY_SELECTOR);
    wait_until(&mut visual, |visual| {
        passkey_dialog_error(&view, visual).as_deref() == Some("The passkeys do not match")
    });

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    click(&mut visual, CANCEL_PASSKEY_SELECTOR);
    assert!(!dialog_open(&mut visual), "cancel closes the dialog");
    drop(visual);
    drop(view);
    cx.update(|_| ());
    assert!(
        adamantine_app::data_dir::unlock(&adamantine_config::data_dir(), passkey(PASSKEY)).is_ok(),
        "the old passkey still unlocks"
    );
}

#[gpui::test]
async fn the_prompt_is_counted_again_after_a_refused_passkey_change(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    new_blank_chat(&mut visual);
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count > 0)
    });
    fill_passkey_dialog(
        &view,
        &mut visual,
        "not the passkey",
        NEW_PASSKEY,
        NEW_PASSKEY,
    );

    submit_passkey_dialog(&view, &mut visual);
    click(&mut visual, CANCEL_PASSKEY_SELECTOR);

    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count > 0)
    });
}

#[gpui::test]
async fn changing_the_passkey_forgets_the_remembered_device(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    assert!(remembered_entry_exists(&store));
    assert!(saved_config().unlock.remember_device);
    close_app(window, view, visual, cx);
    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert!(!remembered_entry_exists(&store));
    assert!(!saved_config().unlock.remember_device);
    assert_eq!(toast_count(&mut visual), 1, "the user is told");
    assert_toast_text(
        &feedback,
        "The passkey is changed. Use the new one to unlock next time.",
    );
    assert_eq!(rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR), None);
}

#[gpui::test]
async fn a_directory_without_a_passkey_says_it_is_not_encrypted(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    submit(&mut visual, "/passkey");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("This data directory is not encrypted, so there is no passkey to change.")
    );
    assert!(!dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
}

fn drawer_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.command_drawer_open())
}

fn drawer_commands(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<&'static str> {
    chat_value(view, visual, |chat, _| chat.drawer_commands())
}

fn open_drawer_with_keys(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.run_until_parked();
    assert!(drawer_open(view, visual), "the shortcut opens the drawer");
}

/// Replaces the whole of the focused composer's text with `text`, as selecting it and typing does.
fn replace_composer_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("ctrl-a backspace");
    type_into_focus(visual, text);
}

/// Opens the drawer on the empty composer, types `query` after its slash, and presses Enter until
/// the command has run: once to take the highlighted name into the composer, once to run it.
fn run_from_drawer(view: &Entity<AppView>, visual: &mut VisualTestContext, query: &str) {
    open_drawer_with_keys(view, visual);
    type_into_focus(visual, query);
    press_enter(visual);
    visual.run_until_parked();
    if composer_text(view, visual).starts_with('/') {
        press_enter(visual);
        visual.run_until_parked();
    }
    assert!(!drawer_open(view, visual), "running closes the drawer");
    assert_eq!(rendered(visual, COMMAND_DRAWER_SELECTOR), None);
}

const DRAFT: &str = "a half-written reply";

#[gpui::test]
async fn the_drawer_opens_on_top_of_the_composer_and_lists_every_command(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);

    open_drawer_with_keys(&view, &mut visual);

    assert!(!dialog_open(&mut visual), "the drawer is not a dialog");
    let drawer = rendered(&mut visual, COMMAND_DRAWER_SELECTOR).expect("the drawer renders");
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    assert!(drawer.bottom() <= composer.top(), "{drawer:?} {composer:?}");
    assert!(drawer.left() >= chat.left() && drawer.right() <= chat.right());
    assert_eq!(drawer_commands(&view, &visual).len(), COMMANDS.len());
    assert_eq!(
        composer_text(&view, &visual),
        "/",
        "the shortcut types the slash"
    );
    assert!(composer_focused(&view, &mut visual));
    let first = drawer_commands(&view, &visual)[0];
    assert!(rendered(&mut visual, leak(drawer_row_selector(first))).is_some());
}

#[gpui::test]
async fn the_drawer_opens_from_every_pane_and_again_on_the_command_being_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[(Role::User, "Hi")]);

    for pane in PANE_FOCUS_KEYS {
        visual.simulate_keystrokes(pane);
        visual.run_until_parked();
        open_drawer_with_keys(&view, &mut visual);
        type_into_focus(&mut visual, "lib");
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!drawer_open(&view, &visual), "{pane}");
        open_drawer_with_keys(&view, &mut visual);
        assert_eq!(composer_text(&view, &visual), "/lib", "{pane}");
        assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/library"));
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!drawer_open(&view, &visual), "{pane}");
        assert!(composer_focused(&view, &mut visual), "{pane}");
        replace_composer_text(&mut visual, "");
    }
}

fn assert_drawer_stays_closed(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.run_until_parked();
    assert!(!drawer_open(view, visual));
    assert_eq!(rendered(visual, COMMAND_DRAWER_SELECTOR), None);
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_while_settings_or_the_library_is_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);

    for command in ["library", "config"] {
        run_from_drawer(&view, &mut visual, command);
        assert!(dialog_open(&mut visual), "{command} opens a modal");

        assert_drawer_stays_closed(&view, &mut visual);

        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!dialog_open(&mut visual), "{command} is closed again");
    }
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_when_the_focus_has_left_an_open_dialog(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_settings(&mut visual);
    let composer = chat_value(&view, &visual, |chat, cx| chat.composer_focus(cx));
    visual.update(|window, cx| window.focus(&composer, cx));
    visual.run_until_parked();
    assert!(dialog_open(&mut visual));
    assert!(
        composer_focused(&view, &mut visual),
        "the focus is outside the dialog"
    );

    assert_drawer_stays_closed(&view, &mut visual);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_while_a_confirmation_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    ask_to_delete(&view, &mut visual, &id);
    assert!(dialog_open(&mut visual));

    assert_drawer_stays_closed(&view, &mut visual);
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_while_the_passkey_dialog_is_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    run_from_drawer(&view, &mut visual, "passkey");
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_some()));

    assert_drawer_stays_closed(&view, &mut visual);
}

#[gpui::test]
async fn the_drawer_filters_by_name_alias_and_description(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    for (text, expected, matched_through) in [
        ("/qui", "/quit", "a name"),
        ("/lorebook", "/worldbook", "an alias"),
        ("/exit", "/quit", "an alias"),
        ("/EMPTY", "/clear", "a description, in any case"),
    ] {
        replace_composer_text(&mut visual, text);
        assert_eq!(
            drawer_commands(&view, &visual),
            [expected],
            "{matched_through}"
        );
        assert!(rendered(&mut visual, leak(drawer_row_selector(expected))).is_some());
    }

    replace_composer_text(&mut visual, "/zzz");
    assert!(!drawer_open(&view, &visual), "nothing matches");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown command /zzz")
    );
}

#[gpui::test]
async fn the_shortcut_never_edits_a_message_being_written(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    type_message(&mut visual, DRAFT);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.run_until_parked();

    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.run_until_parked();

    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), DRAFT);
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn the_drawer_runs_a_command_with_an_empty_draft(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    run_from_drawer(&view, &mut visual, "system");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/system is not available yet")
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn arrow_keys_move_the_highlight_and_enter_takes_it_then_runs_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    assert_eq!(
        drawer_commands(&view, &visual)[..3],
        ["/retry", "/regex", "/report"]
    );

    visual.simulate_keystrokes("down");
    visual.run_until_parked();
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(composer_text(&view, &visual), "/regex");
    assert_eq!(
        chat_note(&view, &visual),
        None,
        "the first Enter only takes it"
    );
    press_enter(&mut visual);
    visual.run_until_parked();

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/regex is not available yet")
    );
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn clicking_a_drawer_row_runs_its_command(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");

    click(&mut visual, leak(drawer_row_selector("/report")));

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/report is not available yet")
    );
    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn one_escape_closes_the_drawer_and_returns_to_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "new");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(
        composer_text(&view, &visual),
        "/new",
        "Escape keeps the text"
    );
    assert_eq!(open_id(&view, &visual), Some(id));
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(chat_note(&view, &visual), None);
}

#[gpui::test]
async fn escape_in_the_drawer_leaves_the_reply_streaming(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    open_drawer_with_keys(&view, &mut visual);

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert!(is_generating(&view, &visual), "Esc closes one layer");
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
}

/// How far in from each side of the composer card the frames draw what is docked on it, which
/// keeps its square bottom corners on the straight part of the card's rounded top edge.
const DOCK_INSET: Pixels = px(22.);

/// Asserts that what is rendered under `selector` rests on the composer card's top edge, the
/// design's inset in from each of the card's sides.
fn assert_docked_on_the_card(visual: &mut VisualTestContext, selector: &'static str) {
    let docked = bounds_of(visual, selector);
    let card = bounds_of(visual, COMPOSER_CARD_SELECTOR);
    assert_eq!(
        docked.bottom(),
        card.top(),
        "{selector} {docked:?} {card:?}"
    );
    assert_eq!(docked.left() - card.left(), DOCK_INSET, "{selector}");
    assert_eq!(card.right() - docked.right(), DOCK_INSET, "{selector}");
}

/// Whether the last frame painted a single quad of `fill` over the whole of `area`.
fn painted_over(visual: &mut VisualTestContext, area: Bounds<Pixels>, fill: Hsla) -> bool {
    visual.update(|window, _| {
        let area = area.scale(window.scale_factor());
        window.painted_quads().iter().any(|quad| {
            // The union, because `Bounds::contains` leaves out the far edges.
            quad.background == Background::from(fill) && quad.bounds.union(&area) == quad.bounds
        })
    })
}

#[gpui::test]
async fn the_drawer_rests_on_the_composer_card_under_the_status_line_too(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &stream.api_url, &[]);

    open_drawer_with_keys(&view, &mut visual);
    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);
    replace_composer_text(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    open_drawer_with_keys(&view, &mut visual);

    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);
    let status = bounds_of(&mut visual, WRITING_STATUS_SELECTOR);
    let drawer = bounds_of(&mut visual, COMMAND_DRAWER_SELECTOR);
    assert!(status.bottom() <= drawer.top(), "{status:?} {drawer:?}");
    visual.simulate_keystrokes("escape");
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
}

/// The height of a category's badge: the 11 px text's line and 1 px of padding over and under it.
const CATEGORY_BADGE_HEIGHT: Pixels = px(17.);

#[gpui::test]
async fn every_drawer_row_ends_in_its_category(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    let heading = bounds_of(&mut visual, COMMAND_DRAWER_HEADING_SELECTOR);
    let first = leak(drawer_row_selector(drawer_commands(&view, &visual)[0]));
    assert!(heading.bottom() <= bounds_of(&mut visual, first).top());

    for command in COMMANDS {
        replace_composer_text(&mut visual, command.name);

        let row = bounds_of(&mut visual, leak(drawer_row_selector(command.name)));
        let category = bounds_of(&mut visual, leak(drawer_category_selector(command.name)));
        assert_eq!(category.right(), row.right(), "{}", command.name);
        assert_eq!(
            category.size.height, CATEGORY_BADGE_HEIGHT,
            "{}",
            command.name
        );
        assert!(
            category.left() > row.center().x,
            "{}: {category:?} {row:?}",
            command.name
        );
        assert!(
            category.top() >= row.top() && category.bottom() <= row.bottom(),
            "{}: {category:?} {row:?}",
            command.name
        );
    }
}

#[gpui::test]
async fn the_drawer_scrolls_to_keep_the_highlighted_row_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    let last = *drawer_commands(&view, &visual)
        .last()
        .expect("the drawer lists commands");
    let drawer = bounds_of(&mut visual, COMMAND_DRAWER_SELECTOR);
    assert!(
        bounds_of(&mut visual, leak(drawer_row_selector(last))).bottom() > drawer.bottom(),
        "the last row starts out of view"
    );

    visual.simulate_keystrokes("up");
    visual.run_until_parked();

    assert_eq!(highlighted_command(&view, &visual), Some(last));
    let row = bounds_of(&mut visual, leak(drawer_row_selector(last)));
    assert!(
        row.top() >= drawer.top() && row.bottom() <= drawer.bottom(),
        "{row:?} {drawer:?}"
    );
}

#[gpui::test]
async fn the_drawer_highlights_the_current_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    let accent = visual.update(|_, cx| Theme::global(cx).accent);

    for (keys, current) in [
        (None, "/retry"),
        (Some("down"), "/regex"),
        (Some("down"), "/report"),
        (Some("up"), "/regex"),
    ] {
        if let Some(keys) = keys {
            visual.simulate_keystrokes(keys);
            visual.run_until_parked();
        }
        for name in ["/retry", "/regex", "/report"] {
            let row = bounds_of(&mut visual, leak(drawer_row_selector(name)));
            assert_eq!(
                painted_over(&mut visual, row, accent),
                name == current,
                "{name} while {current} is current"
            );
        }
    }
}

#[gpui::test]
async fn the_drawer_stays_inside_the_chat_in_the_smallest_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    open_drawer_with_keys(&view, &mut visual);
    visual.run_until_parked();

    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let drawer = bounds_of(&mut visual, COMMAND_DRAWER_SELECTOR);
    assert!(drawer.top() >= chat.top(), "{drawer:?} {chat:?}");
    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);

    for command in COMMANDS {
        replace_composer_text(&mut visual, command.name);

        let row = bounds_of(&mut visual, leak(drawer_row_selector(command.name)));
        let category = bounds_of(&mut visual, leak(drawer_category_selector(command.name)));
        assert!(
            category.right() <= row.right(),
            "{}: {category:?} {row:?}",
            command.name
        );
    }
}

/// Opens a chat whose character's card can no longer be read, which docks the banner about its
/// roles. Returns the ids of that chat and of one without the problem.
fn open_chat_with_unreadable_character(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, String, String) {
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    new_blank_chat(&mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    corrupt_stored_card("ada-lovelace");
    click_row(&mut visual, &first);
    (view, visual, first, second)
}

#[gpui::test]
async fn the_banner_is_a_neutral_card_resting_on_the_composer_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _first, _second) = open_chat_with_unreadable_character(cx);

    assert_docked_on_the_card(&mut visual, DOCKED_BANNER_SELECTOR);
    let banner = bounds_of(&mut visual, DOCKED_BANNER_SELECTOR);
    let fill = visual.update(|_, cx| Theme::global(cx).foreground.alpha(0.08));
    assert!(painted_over(&mut visual, banner, fill), "{banner:?}");
    let dismiss = bounds_of(&mut visual, BANNER_DISMISS_SELECTOR);
    let review = bounds_of(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);
    assert!(dismiss.bottom() <= review.top(), "{dismiss:?} {review:?}");
    assert!(dismiss.left() > review.right(), "{dismiss:?} {review:?}");
}

#[gpui::test]
async fn a_closed_banner_stays_closed_until_the_chat_is_opened_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, second) = open_chat_with_unreadable_character(cx);

    click(&mut visual, BANNER_DISMISS_SELECTOR);

    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    click_row(&mut visual, &first);
    assert_eq!(
        rendered(&mut visual, DOCKED_BANNER_SELECTOR),
        None,
        "the chat is already open"
    );

    click_row(&mut visual, &second);
    click_row(&mut visual, &first);

    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
}

#[gpui::test]
async fn a_closed_banner_returns_when_the_problem_changes_inside_the_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _second) = open_chat_with_unreadable_character(cx);
    click(&mut visual, BANNER_DISMISS_SELECTOR);

    // Choosing a persona reads the session again.
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(Some("charles")),
    );
    assert_eq!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(
        chosen_roles(&view, &visual).and_then(|chosen| chosen.persona),
        Some("charles".to_owned())
    );
    assert_eq!(
        rendered(&mut visual, DOCKED_BANNER_SELECTOR),
        None,
        "the problem is the one that was closed"
    );

    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE characters SET alternate_greetings = '[1]' WHERE slug = 'ada-lovelace'",
            [],
        )
        .expect("the card is corrupted differently");
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option_selector(None),
    );

    assert_eq!(open_id(&view, &visual), Some(first));
    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
}

#[gpui::test]
async fn the_open_drawer_takes_the_banners_place_on_the_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _first, _second) = open_chat_with_unreadable_character(cx);

    open_drawer_with_keys(&view, &mut visual);

    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);
    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert_docked_on_the_card(&mut visual, DOCKED_BANNER_SELECTOR);
}

#[gpui::test]
async fn moving_the_focus_elsewhere_closes_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    // GPUI reports focus changes only for the active window.
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
    open_drawer_with_keys(&view, &mut visual);

    visual.deactivate_window();
    visual.run_until_parked();
    assert!(drawer_open(&view, &visual), "switching windows keeps it");
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert!(
        !composer_focused(&view, &mut visual),
        "the focus stays where it went"
    );
}

#[gpui::test]
async fn a_slash_in_an_empty_composer_opens_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "/");

    assert!(drawer_open(&view, &visual));
    assert!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR).is_some());
    assert_eq!(
        composer_text(&view, &visual),
        "/",
        "the slash stays in the composer"
    );
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(drawer_commands(&view, &visual).len(), COMMANDS.len());

    type_into_focus(&mut visual, "lib");
    assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/library"));
    assert_eq!(composer_text(&view, &visual), "/lib");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "/lib");

    visual.simulate_keystrokes("backspace");
    visual.run_until_parked();
    assert!(drawer_open(&view, &visual), "the next edit opens it again");
}

#[gpui::test]
async fn a_slash_typed_into_a_draft_does_not_open_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "and/or /");

    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "and/or /");
}

#[gpui::test]
async fn typing_two_slashes_sends_a_message_that_starts_with_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    type_message(&mut visual, "//");
    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "//");

    type_into_focus(&mut visual, "hello");
    assert_eq!(
        composer_text(&view, &visual),
        "//hello",
        "the caret is after the slashes"
    );
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_messages(&id)[0], (Role::User, "/hello".to_owned()));
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("/hello"), "{prompts:?}");
    assert!(!prompts[0].contains("//hello"), "{prompts:?}");
}

#[gpui::test]
async fn a_slash_after_the_shortcut_starts_a_message_that_begins_with_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    type_into_focus(&mut visual, "/");

    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "//");
}

#[gpui::test]
async fn slash_sidebar_from_the_drawer_toggles_the_sidebar(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "sidebar");
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    assert!(saved_config().window.sidebar_collapsed);

    run_from_drawer(&view, &mut visual, "sidebar");
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    assert!(!saved_config().window.sidebar_collapsed);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_config_from_the_drawer_opens_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "settings");

    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn slash_library_from_the_drawer_opens_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);

    run_from_drawer(&view, &mut visual, "library");

    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn slash_preset_from_the_drawer_opens_the_sampling_chip_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "preset");

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    assert_eq!(composer_text(&view, &visual), "");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
}

#[gpui::test]
async fn slash_character_from_the_drawer_puts_the_focus_in_the_character_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    run_from_drawer(&view, &mut visual, "character");

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    type_into_focus(&mut visual, "bob");
    activate_focused(&mut visual);
    assert_eq!(stored_roles(&id).0.as_deref(), Some("bob-builder"));
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_composer_from_the_drawer_focuses_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);

    run_from_drawer(&view, &mut visual, "composer");

    assert!(composer_focused(&view, &mut visual));
    // Only closing the drawer would keep the focus too, but would leave the typed command.
    assert_eq!(composer_text(&view, &visual), "", "the command ran");
    assert_eq!(chat_note(&view, &visual), None);
}

/// A credential store that is never reachable and counts how often it is asked.
#[derive(Debug, Default)]
struct UnreachableStore {
    calls: AtomicUsize,
}

impl UnreachableStore {
    fn refuse<T>(&self) -> Result<T, CredentialStoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(CredentialStoreError {
            message: "the keychain is locked".to_owned(),
        })
    }
}

impl CredentialStore for UnreachableStore {
    fn get(&self, _account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        self.refuse()
    }

    fn set(&self, _account: &str, _secret: &[u8]) -> Result<(), CredentialStoreError> {
        self.refuse()
    }

    fn delete(&self, _account: &str) -> Result<(), CredentialStoreError> {
        self.refuse()
    }
}

#[gpui::test]
async fn changing_the_passkey_without_a_remembered_device_never_asks_the_credential_store(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = Arc::new(UnreachableStore::default());
    let (window, view) = open_app_configured(
        cx,
        Config::default(),
        encrypted_dir_startup(),
        dev_update_check(),
        None,
        Environment::default(),
        Some(store.clone()),
    );
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    assert!(showing_layout(&view, &visual));

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    assert_eq!(toast_count(&mut visual), 1, "the user is told");
    assert_toast_text(
        &feedback,
        "The passkey is changed. Use the new one to unlock next time.",
    );
    assert_eq!(rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR), None);
    assert_eq!(store.calls.load(Ordering::SeqCst), 0);
}

#[gpui::test]
async fn an_unlock_event_that_arrives_while_an_attempt_runs_is_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    let screen = unlock_screen(&view, &visual);

    visual.simulate_input(PASSKEY);
    screen.update(&mut visual, |_, cx| {
        cx.emit(ScreenEvent::Unlock);
        cx.emit(ScreenEvent::Unlock);
    });
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
}

#[gpui::test]
async fn pane_shortcuts_move_focus_and_expand_collapsed_panes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    let (view, mut visual) = open_visual_app_with_config(cx, config, plaintext_startup());
    for (index, key) in PANE_FOCUS_KEYS.into_iter().enumerate() {
        let before = visual.update(|window, cx| window.focused(cx));
        visual.simulate_keystrokes(key);
        visual.run_until_parked();
        let after = visual.update(|window, cx| window.focused(cx));
        assert_ne!(before, after, "{key} must move focus to its pane");
        visual.update(|window, cx| {
            let view = view.read(cx);
            let focus = match index {
                0 => view.sidebar().read(cx).focus_handle(cx),
                1 => view.chat().read(cx).focus_handle(cx),
                2 => view.chat().read(cx).composer_focus(cx),
                _ => unreachable!(),
            };
            assert!(
                focus.is_focused(window),
                "{key} must focus the requested pane"
            );
        });
    }
    assert!(!view.read_with(&visual, |view, _| view.sidebar_collapsed()));
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
}

#[gpui::test]
async fn sidebar_arrows_select_without_opening_and_enter_opens_the_focused_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("First session", 1), ("Second session", 2)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let ids = view.read_with(&visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .sessions()
            .iter()
            .map(|s| s.id.clone())
            .collect::<Vec<_>>()
    });
    let originally_open = open_id(&view, &visual);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.simulate_keystrokes("down down");
    visual.run_until_parked();
    assert_eq!(open_id(&view, &visual), originally_open);
    activate_focused(&mut visual);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
    visual.simulate_keystrokes("up");
    activate_focused(&mut visual);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
}

#[gpui::test]
async fn keyboard_only_unlock_create_send_stop_retry_and_switch_branches(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let partial = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("Location", format!("{}/completions", partial.api_url)),
            )
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_replies(&runtime, &server, &["The retried reply"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    let (view, mut visual) = open_chatting(cx, &format!("{}/v1", server.uri()), startup);

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("tab");
    activate_focused(&mut visual);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    assert!(listed_names(&view, &visual).is_empty());

    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.simulate_input("clear");
    activate_focused(&mut visual);
    assert_eq!(listed_names(&view, &visual).len(), 1);
    assert!(open_id(&view, &visual).is_some());
    assert!(shown_texts(&view, &visual).is_empty());

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[2]);
    visual.simulate_input("Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    assert!(rendered(&mut visual, STOP_SELECTOR).is_some());
    assert_eq!(shown_texts(&view, &visual), ["Tell a story"]);

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "A partial reply"]
    );
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, STOP_SELECTOR), None);

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("down down tab");
    activate_focused(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "The retried reply"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("down down tab");
    activate_focused(&mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "A partial reply"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("1/2".to_owned())]
    );

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("up tab");
    let space = Keystroke {
        modifiers: Modifiers::none(),
        key: "space".to_owned(),
        key_char: None,
    };
    visual.simulate_event(KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    visual.simulate_event(KeyUpEvent { keystroke: space });
    settle_stored_work(&mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "The retried reply"]
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn message_actions_are_reachable_by_tab_and_enter(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );
    // The row's controls come in reading order: the reasoning above the reply, then the
    // actions below it.
    focus_message(&mut visual, 1);
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    assert!(reasoning_open(&view, &visual, 1));
    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("The **answer**.")
    );
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some(THINKING_REPLY)
    );
    keys(&mut visual, "escape");
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));

    focus_message(&mut visual, 1);
    keys(&mut visual, "tab tab tab tab tab tab");
    activate_focused(&mut visual);
    assert_eq!(raw_text(&view, &visual, 1).as_deref(), Some(THINKING_REPLY));
}

/// Moves the keyboard focus to message `index`, counting from the top of the list.
fn focus_message(visual: &mut VisualTestContext, index: usize) {
    keys(visual, PANE_FOCUS_KEYS[1]);
    keys(visual, &"down ".repeat(index + 1));
}

fn clipboard_text(visual: &mut VisualTestContext) -> Option<String> {
    visual.read_from_clipboard().and_then(|item| item.text())
}

#[gpui::test]
async fn a_focused_message_takes_the_branch_retry_copy_and_edit_keys(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");

    focus_message(&mut visual, 1);
    keys(&mut visual, "r");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);

    focus_message(&mut visual, 1);
    keys(&mut visual, "left");
    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);
    keys(&mut visual, "left");
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello", "first answer"],
        "there is no branch before the first"
    );
    keys(&mut visual, "right");
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello", "second answer"],
        "the message keeps the focus across a branch switch"
    );

    keys(&mut visual, "c");
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("second answer")
    );

    keys(&mut visual, "e");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("second answer")
    );
    keys(&mut visual, "left");
    type_text(&mut visual, "recf");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("second answerecfr"),
        "in the editor those keys move the caret and type"
    );
    assert_eq!(
        open_id(&view, &visual).as_ref(),
        Some(&id),
        "nothing forked"
    );
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(completion_prompts(&runtime, &server).len(), 2);
    assert_eq!(stored_messages(&id).len(), 3);
}

const FOUR_MESSAGES: [(Role, &str); 4] = [
    (Role::User, "Question"),
    (Role::Assistant, "Answer"),
    (Role::User, "More"),
    (Role::Assistant, "Even more"),
];

fn owned(messages: &[(Role, &str)]) -> Vec<(Role, String)> {
    messages
        .iter()
        .map(|(role, text)| (*role, (*text).to_owned()))
        .collect()
}

/// Waits until a session other than `original` is open and returns its id.
fn wait_for_fork(view: &Entity<AppView>, visual: &mut VisualTestContext, original: &str) -> String {
    wait_until(visual, |visual| {
        open_id(view, visual).is_some_and(|open| open != original)
    });
    open_id(view, visual).expect("a session is open")
}

#[gpui::test]
async fn f_on_a_focused_message_forks_the_session_up_to_it_and_opens_the_fork(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);

    focus_message(&mut visual, 1);
    keys(&mut visual, "f");
    let fork = wait_for_fork(&view, &mut visual, &id);

    let name = format!("{CHAT_NAME} (fork)");
    assert_eq!(chat_shows(&view, &visual), Some((name.clone(), 2)));
    assert_eq!(listed_names(&view, &visual), [name, CHAT_NAME.to_owned()]);
    assert_eq!(shown_messages(&view, &visual), owned(&FOUR_MESSAGES[..2]));
    assert_eq!(stored_messages(&fork), owned(&FOUR_MESSAGES[..2]));
    assert_eq!(stored_messages(&id), owned(&FOUR_MESSAGES));

    forget_clipboard(&mut visual);
    keys(&mut visual, "down c");
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("Question"),
        "the message list of the fork has the focus"
    );
}

#[gpui::test]
async fn forking_waits_for_the_database_off_the_ui_thread_and_adds_one_fork_at_a_time(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);
    focus_message(&mut visual, 1);
    let (release, holder) = hold_write_lock();

    keys(&mut visual, "f f");
    assert_eq!(
        open_id(&view, &visual),
        Some(id.clone()),
        "the view answers while the fork waits for the write lock"
    );
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    let fork = wait_for_fork(&view, &mut visual, &id);

    assert_eq!(stored_sessions().len(), 2);

    focus_message(&mut visual, 0);
    keys(&mut visual, "f");
    wait_for_fork(&view, &mut visual, &fork);
    assert_eq!(
        listed_names(&view, &visual)[0],
        format!("{CHAT_NAME} (fork) (fork)")
    );
}

#[gpui::test]
async fn a_messages_action_row_and_menu_both_fork_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);

    hover(&mut visual, leak(message_selector(2)));
    click(&mut visual, leak(fork_selector(2)));
    let from_button = wait_for_fork(&view, &mut visual, &id);
    assert_eq!(stored_messages(&from_button), owned(&FOUR_MESSAGES[..3]));

    click_row(&mut visual, &id);
    focus_message(&mut visual, 0);
    keys(&mut visual, "shift-f10");
    // A user message's entries are Copy, Edit, Fork and Raw.
    choose_from_menu(&mut visual, 3);
    let from_menu = wait_for_fork(&view, &mut visual, &id);
    assert_eq!(stored_messages(&from_menu), owned(&FOUR_MESSAGES[..1]));
}

#[gpui::test]
async fn a_reply_that_cannot_be_stored_stays_on_screen_marked_unsaved_with_retry(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(
        &runtime,
        &server,
        &["Words already read", "A stored answer"],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.execute_batch(
        "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
    )
    .expect("the trigger is created");

    send_message(&view, &mut visual, "Hello");

    let error = chat_error(&view, &visual).expect("the failure is shown");
    assert!(error.contains("injected reply failure"), "{error}");
    assert_eq!(draft(&view, &visual).as_deref(), Some("Words already read"));
    assert!(chat_value(&view, &visual, |chat, _| chat.is_draft_unsaved()));
    assert!(rendered(&mut visual, UNSAVED_DRAFT_SELECTOR).is_some());
    assert_eq!(stored_messages(&id), [(Role::User, "Hello".to_owned())]);

    db.execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(draft(&view, &visual), None);
    assert_eq!(rendered(&mut visual, UNSAVED_DRAFT_SELECTOR), None);
    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "A stored answer".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_reply_that_cannot_be_stored_is_saved_as_it_was_read_with_save(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["Words already read"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.execute_batch(
        "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
    )
    .expect("the trigger is created");
    send_message(&view, &mut visual, "Hello");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_draft_unsaved()));

    let first_error = chat_error(&view, &visual);
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| {
        chat_error(&view, visual) != first_error
    });
    let error = chat_error(&view, &visual).expect("the failed save is shown");
    assert!(error.starts_with("The reply could not be saved"), "{error}");
    assert!(error.contains("injected reply failure"), "{error}");
    assert_eq!(draft(&view, &visual).as_deref(), Some("Words already read"));
    assert!(rendered(&mut visual, SAVE_UNSAVED_SELECTOR).is_some());

    db.execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| draft(&view, visual).is_none());

    let stored = [
        (Role::User, "Hello".to_owned()),
        (Role::Assistant, "Words already read".to_owned()),
    ];
    assert_eq!(stored_messages(&id), stored);
    wait_until(&mut visual, |visual| {
        shown_messages(&view, visual) == stored
    });
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, UNSAVED_DRAFT_SELECTOR), None);
    let completions = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .count();
    assert_eq!(completions, 1, "the model is not asked again");
}

#[gpui::test]
async fn a_fork_that_cannot_be_stored_is_reported_under_the_messages(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
        .execute_batch(
            "CREATE TRIGGER refuse_forks BEFORE INSERT ON sessions
             BEGIN SELECT RAISE(ABORT, 'injected fork failure'); END;",
        )
        .expect("the trigger is created");

    focus_message(&mut visual, 1);
    keys(&mut visual, "f");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("the failure is shown");
    assert!(error.contains("injected fork failure"), "{error}");
    assert_eq!(open_id(&view, &visual), Some(id));
    assert_eq!(stored_sessions().len(), 1);
}

#[gpui::test]
async fn retry_is_not_a_key_of_a_user_message(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );

    focus_message(&mut visual, 0);
    keys(&mut visual, "r");

    assert!(!is_generating(&view, &visual));
    assert!(completion_prompts(&runtime, &server).is_empty());
    assert_eq!(stored_messages(&id).len(), 2);
    keys(&mut visual, "c");
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Question"));
}

fn header_of(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> MessageHeader {
    chat_value(view, visual, |chat, cx| chat.message_header(index, cx))
        .unwrap_or_else(|| panic!("row {index} has a header"))
}

/// The laid out parts of the header of row `index`: the portrait, the name and the timestamp.
fn header_bounds(visual: &mut VisualTestContext, index: usize) -> [Bounds<Pixels>; 3] {
    [
        header_portrait_selector(index),
        author_selector(index),
        timestamp_selector(index),
    ]
    .map(|selector| {
        rendered(visual, leak(selector.clone()))
            .unwrap_or_else(|| panic!("{selector} is not rendered"))
    })
}

const SENT_AT: &str = "2020-03-04T12:00:00Z";

/// Stores a session of the characters with `characters`, the first of them being the solo
/// character when there is only one, with `persona` and the `(role, speaker)` messages, all sent
/// at [`SENT_AT`].
fn store_cast_session(
    characters: &[&str],
    persona: Option<&str>,
    messages: &[(Role, Option<&str>)],
) -> (Startup, String) {
    let (startup, id) = startup_with_roles(&[]);
    let mut db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let mut session = sessions_store::open_session(&db, &id).expect("session opens");
    match characters {
        [solo] => session.character = Some((*solo).to_owned()),
        group => {
            session.characters = group
                .iter()
                .map(|slug| adamantine_core::group_chat::CharacterAttachment::new(*slug))
                .collect();
        }
    }
    session.persona = persona.map(str::to_owned);
    let mut parent = None;
    for (role, speaker) in messages {
        let mut message = adamantine_core::session::Message::new(*role, "Words".to_owned());
        message.timestamp = SENT_AT.to_owned();
        message.speaker = speaker.map(str::to_owned);
        parent = Some(session.tree.push(parent, message));
    }
    db.save_session(&id, &session).expect("session is stored");
    (startup, id)
}

#[gpui::test]
async fn message_headers_name_the_author_and_say_when_the_message_was_sent(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(
        &["ada-lovelace"],
        Some("charles"),
        &[(Role::Assistant, None), (Role::User, None)],
    );
    let (view, visual) = open_visual_app_with(cx, startup);
    let sent = adamantine_app::message_header::sent_label(SENT_AT);

    let reply = header_of(&view, &visual, 0);
    assert_eq!(
        (reply.name.as_str(), reply.sent_at.as_ref()),
        ("Ada Lovelace", Some(&sent))
    );
    assert!(sent.starts_with("2020-03-04 "), "{sent}");
    let question = header_of(&view, &visual, 1);
    assert_eq!(
        (question.name.as_str(), question.sent_at.as_ref()),
        ("Charles", Some(&sent))
    );
}

#[gpui::test]
async fn the_chat_pane_has_no_title_header_and_messages_start_at_its_top(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(&["ada-lovelace"], None, &[(Role::Assistant, None)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let portrait = bounds_of(&mut visual, leak(header_portrait_selector(0)));

    assert_eq!(
        list.top(),
        chat.top(),
        "nothing is drawn above the messages"
    );
    assert_eq!(portrait.top() - chat.top(), px(16.));
    assert_eq!(portrait.left() - chat.left(), px(20.));
}

/// Layout lands on device pixels, so a length the frame gives is met to within one.
#[track_caller]
fn assert_near(actual: Pixels, expected: f32, what: &str) {
    assert!(
        (actual - px(expected)).abs() <= px(1.),
        "{what}: {actual:?}, expected {expected}px"
    );
}

/// The text of message row `index` as laid out: its body without the focus outline that the
/// rendered markdown reserves around it.
fn body_text_bounds(visual: &mut VisualTestContext, index: usize) -> Bounds<Pixels> {
    bounds_of(visual, leak(body_selector(index))).dilate(px(-2.))
}

/// A chat of a reply taller than its portrait, then a one-line message of the user and of the
/// character.
fn open_framed_chat(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (view, visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::Assistant, "one\ntwo\nthree\nfour"),
            (Role::User, "Words"),
            (Role::Assistant, "Words"),
        ],
    );
    (view, visual)
}

#[gpui::test]
async fn a_message_puts_its_portrait_beside_the_name_time_and_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);

    let [portrait, name, time] = header_bounds(&mut visual, 2);
    let text = body_text_bounds(&mut visual, 2);

    assert_eq!(portrait.size, size(px(40.), px(60.)));
    assert_near(
        portrait.left() - chat.left(),
        20.,
        "the lane's side padding",
    );
    assert_near(name.top() - portrait.top(), 0., "the rows are top aligned");
    assert_near(name.left() - portrait.right(), 12., "portrait to column");
    assert_near(time.left() - name.right(), 8., "name to time");
    assert_near(text.left() - name.left(), 0., "the text starts the column");
    assert_near(
        text.right() - chat.right(),
        -20.,
        "the column fills the lane",
    );
    assert_near(text.top() - name.bottom(), 4., "header to text");
    assert_near(name.size.height, 19., "the 14 px name");
    assert_near(time.size.height, 16., "the 12 px time");
    assert_near(text.size.height, 20., "one line of 15 px text");
}

#[gpui::test]
async fn a_users_message_mirrors_the_row_and_hangs_its_text_at_the_right(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);

    let [portrait, name, time] = header_bounds(&mut visual, 1);
    let text = body_text_bounds(&mut visual, 1);

    assert_near(
        chat.right() - portrait.right(),
        20.,
        "the lane's side padding",
    );
    assert_near(portrait.left() - name.right(), 12., "column to portrait");
    assert_near(name.left() - time.right(), 8., "time to name");
    assert_near(text.right() - name.right(), 0., "the text ends the column");
    assert_near(text.top() - name.bottom(), 4., "header to text");
    assert!(
        text.size.width < chat.size.width / 2.,
        "a short text takes no more than its own width: {text:?} {chat:?}"
    );
}

#[gpui::test]
async fn messages_are_24_pixels_apart_under_the_taller_of_portrait_and_text(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);

    let [first, ..] = header_bounds(&mut visual, 0);
    let first_text = body_text_bounds(&mut visual, 0);
    let [second, ..] = header_bounds(&mut visual, 1);
    let second_text = body_text_bounds(&mut visual, 1);
    let [third, ..] = header_bounds(&mut visual, 2);

    assert!(
        first_text.bottom() > first.bottom(),
        "{first_text:?} {first:?}"
    );
    assert_near(second.top() - first_text.bottom(), 24., "under a tall text");
    assert!(second_text.bottom() < second.bottom(), "{second_text:?}");
    assert_near(third.top() - second.bottom(), 24., "under a portrait");
}

#[gpui::test]
async fn a_messages_actions_hang_under_its_text_in_its_column(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);

    for (index, outermost) in [(1, raw_toggle_selector(1)), (2, retry_row_selector(2))] {
        hover(&mut visual, leak(message_selector(index)));
        let row = bounds_of(&mut visual, leak(message_selector(index)));
        let [_, name, _] = header_bounds(&mut visual, index);
        let text = body_text_bounds(&mut visual, index);
        let button = bounds_of(&mut visual, leak(outermost));

        if index == 1 {
            assert_near(
                button.right() - name.right(),
                0.,
                "the user's actions end the column",
            );
        } else {
            assert_near(
                button.left() - name.left(),
                0.,
                "the actions start the column",
            );
        }
        assert!(button.top() >= text.bottom(), "{button:?} {text:?}");
        assert!(button.bottom() <= row.bottom(), "{button:?} {row:?}");

        hover(&mut visual, leak(copy_selector(index)));
        assert_eq!(rows_showing_actions(&mut visual, 3), [index]);
    }
}

#[gpui::test]
async fn a_table_in_the_users_message_keeps_the_width_of_the_column(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let table = "| first column | second column |\n|---|---|\n| a | b |";
    let quoted = "> | first column | second column |\n> |---|---|\n> | a | b |";
    let html = "<table><tr><td>first column</td><td>second column</td></tr></table>";
    let wrapped_html =
        "<div>\n<TABLE><tr><td>first column</td><td>second column</td></tr></TABLE>\n</div>";
    let tables = [table, quoted, html, wrapped_html];
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &tables.map(|text| (Role::User, text)),
    );
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);

    for index in 0..tables.len() {
        let [portrait, ..] = header_bounds(&mut visual, index);
        let text = body_text_bounds(&mut visual, index);

        assert_near(
            portrait.left() - text.right(),
            12.,
            "the text ends the column",
        );
        assert!(
            text.size.width > chat.size.width / 2.,
            "message {index} is squeezed: {text:?}"
        );
    }
}

#[gpui::test]
async fn a_long_paragraph_of_the_user_wraps_clear_of_the_replies_portraits(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let paragraph = "word ".repeat(80);
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, &paragraph), (Role::Assistant, &paragraph)],
    );
    let [_, name, _] = header_bounds(&mut visual, 0);

    let mine = body_text_bounds(&mut visual, 0);
    let reply = body_text_bounds(&mut visual, 1);

    assert!(mine.size.height > px(40.), "the paragraph wraps: {mine:?}");
    assert_near(
        mine.left() - reply.left(),
        0.,
        "the text starts where the reply's does",
    );
    assert_near(mine.right() - name.right(), 0., "the text ends the column");
}

#[gpui::test]
async fn a_link_in_the_users_message_opens_where_its_block_hangs_at_the_right(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "[a link of my own](https://example.com/mine)")],
    );
    let text = body_text_bounds(&mut visual, 0);

    visual.simulate_click(
        point(text.right() - px(4.), text.center().y),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/mine")
    );
}

#[gpui::test]
async fn a_link_on_a_shorter_line_of_the_users_message_opens_at_the_left_of_its_block(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(
            Role::User,
            "a first line that is much longer than the second\n[mine](https://example.com/mine)",
        )],
    );
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let [_, name, _] = header_bounds(&mut visual, 0);
    let text = body_text_bounds(&mut visual, 0);
    assert_near(text.right() - name.right(), 0., "the block ends the column");
    assert!(
        text.size.width < chat.size.width / 2.,
        "the block takes no more than its longest line: {text:?} {chat:?}"
    );
    assert_near(text.size.height, 41., "two lines of 15 px text");

    visual.simulate_click(
        point(text.left() + px(4.), text.bottom() - text.size.height / 4.),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/mine")
    );
}

#[gpui::test]
async fn headers_use_the_pictures_of_the_character_and_the_persona(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = store_cast_session(
        &["ada-lovelace"],
        Some("charles"),
        &[(Role::Assistant, None), (Role::User, None)],
    );
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let picture = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    adamantine_app::characters::set_character_picture(&db, "ada-lovelace", picture)
        .expect("the character picture is stored");
    let character = adamantine_app::characters::character_picture(&db, "ada-lovelace")
        .expect("the picture is read");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        header_of(&view, &visual, 0)
            .picture
            .map(|picture| picture.bytes.clone()),
        character
    );
    assert!(
        header_of(&view, &visual, 1).picture.is_none(),
        "a persona without a picture gets a monogram"
    );

    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        adamantine_app::characters::set_persona_picture(db, "charles", picture)
            .expect("the persona picture is stored");
    });
    click_row(&mut visual, &id);

    assert!(header_of(&view, &visual, 1).picture.is_some());
}

#[gpui::test]
async fn each_speaker_of_a_group_chat_is_named_over_their_messages(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(
        &["ada-lovelace", "bob-builder"],
        None,
        &[
            (Role::User, None),
            (Role::Assistant, Some("bob-builder")),
            (Role::Assistant, Some("ada-lovelace")),
            (Role::Assistant, Some("gone-away")),
            (Role::Assistant, None),
            (Role::System, None),
        ],
    );
    let (view, visual) = open_visual_app_with(cx, startup);

    let names: Vec<String> = (0..6)
        .map(|index| header_of(&view, &visual, index).name)
        .collect();

    assert_eq!(
        names,
        [
            "User",
            "Bob Builder",
            "Ada Lovelace",
            "gone-away",
            "Assistant",
            "System"
        ]
    );
}

#[gpui::test]
async fn the_streaming_row_is_headed_by_the_character(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (startup, _) = store_cast_session(&["ada-lovelace"], None, &[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();

    assert_eq!(header_of(&view, &visual, 0).name, "User");
    let draft = header_of(&view, &visual, 1);
    assert_eq!((draft.name.as_str(), draft.sent_at), ("Ada Lovelace", None));
    assert!(rendered(&mut visual, leak(header_portrait_selector(1))).is_some());
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// The rows, among the first `count`, whose action row is visible.
fn rows_showing_actions(visual: &mut VisualTestContext, count: usize) -> Vec<usize> {
    (0..count)
        .filter(|&index| rendered(visual, leak(shown_actions_selector(index))).is_some())
        .collect()
}

fn hover(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"));
    visual.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
async fn the_action_row_shows_on_hover_and_while_the_message_has_the_focus(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());

    hover(&mut visual, leak(message_selector(1)));
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    let text = body_text_bounds(&mut visual, 1);
    let actions = rendered(&mut visual, leak(shown_actions_selector(1))).expect("shown");
    assert!(
        text.bottom() <= actions.top(),
        "the actions are under the reply"
    );
    hover(&mut visual, leak(message_selector(0)));
    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
    hover(&mut visual, COMPOSER_SELECTOR);
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());

    focus_message(&mut visual, 1);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    keys(&mut visual, "up");
    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
    keys(&mut visual, "tab");
    assert_eq!(
        rows_showing_actions(&mut visual, 2),
        [0],
        "the row keeps its actions while one of them has the focus"
    );
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());
}

#[gpui::test]
async fn the_streaming_row_shows_its_action_on_hover_and_focus_and_keeps_the_focus_once_stored(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());

    hover(&mut visual, DRAFT_SELECTOR);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    click(&mut visual, leak(copy_selector(1)));
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Partial"));
    for action in [
        retry_row_selector(1),
        edit_selector(1),
        fork_selector(1),
        raw_toggle_selector(1),
    ] {
        assert_eq!(rendered(&mut visual, leak(action)), None);
    }
    hover(&mut visual, COMPOSER_SELECTOR);

    focus_message(&mut visual, 1);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    keys(&mut visual, "c");
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Partial"));
    keys(&mut visual, "tab");

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    assert_eq!(
        rows_showing_actions(&mut visual, 2),
        [1],
        "the stored reply takes over the focus of the streaming row"
    );
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    activate_focused(&mut visual);
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("Partial"),
        "the focused Copy button is still focused once the reply is stored"
    );
    keys(&mut visual, "e");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
}

#[gpui::test]
async fn when_the_focused_row_goes_away_the_message_list_takes_the_focus(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);

    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();
    keys(&mut visual, "down");

    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
}

fn menu_is_open(visual: &mut VisualTestContext) -> bool {
    rendered(visual, ROW_MENU_SELECTOR).is_some()
}

/// Chooses the entry `downs` presses of Down into the open menu, which pass over the entries
/// that are disabled and wrap around at the end.
fn choose_from_menu(visual: &mut VisualTestContext, downs: usize) {
    assert!(menu_is_open(visual), "no menu is open");
    for _ in 0..downs {
        keys(visual, "down");
    }
    keys(visual, "enter");
}

fn right_click_at(visual: &mut VisualTestContext, position: gpui::Point<Pixels>) {
    visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    visual.run_until_parked();
}

fn forget_clipboard(visual: &mut VisualTestContext) {
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
}

#[gpui::test]
async fn shift_f10_and_the_menu_key_open_the_focused_messages_menu_and_closing_it_returns_the_focus(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );

    // A reply's entries are Retry, Copy, Edit, Fork and Raw.
    for opener in ["shift-f10", "menu"] {
        focus_message(&mut visual, 1);
        forget_clipboard(&mut visual);
        keys(&mut visual, opener);
        choose_from_menu(&mut visual, 2);
        assert_eq!(
            clipboard_text(&mut visual).as_deref(),
            Some("Answer"),
            "{opener}"
        );
        assert!(!menu_is_open(&mut visual));
        forget_clipboard(&mut visual);
        keys(&mut visual, "c");
        assert_eq!(
            clipboard_text(&mut visual).as_deref(),
            Some("Answer"),
            "the message has the focus again after {opener}"
        );
    }

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 5);
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.raw_text(1, cx)).as_deref(),
        Some("Answer")
    );

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 3);
    type_text(&mut visual, "!");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("Answer!"),
        "choosing Edit leaves the focus in the editor"
    );
}

#[gpui::test]
async fn a_message_menu_offers_the_branches_it_can_move_to(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");
    focus_message(&mut visual, 1);
    keys(&mut visual, "r");
    wait_for_idle_chat(&view, &mut visual);
    focus_message(&mut visual, 1);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello", "second answer"],
        "on the first branch the disabled Previous branch is passed over"
    );
}

#[gpui::test]
async fn the_menu_opens_where_it_was_asked_for(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages: Vec<(Role, String)> = (0..30)
        .map(|number| (Role::User, format!("message {number}")))
        .collect();
    let messages: Vec<(Role, &str)> = messages
        .iter()
        .map(|(role, text)| (*role, text.as_str()))
        .collect();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);

    focus_message(&mut visual, 29);
    for _ in 0..4 {
        keys(&mut visual, "up");
    }
    draw_again(&mut visual);
    keys(&mut visual, "shift-f10");
    let row = rendered(&mut visual, leak(message_selector(25))).expect("the row is drawn");
    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("the menu is open");
    assert!(
        (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
        "a menu opened by key sits at its row in a scrolled list: menu {menu:?}, row {row:?}"
    );
    keys(&mut visual, "escape");
    assert!(!menu_is_open(&mut visual));

    let position = rendered(&mut visual, leak(body_selector(26)))
        .expect("the message is drawn")
        .center();
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    right_click_at(&mut visual, position);
    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("right-click opens the menu");
    assert!(
        (menu.top() - position.y).abs() < px(2.) && (menu.left() - position.x).abs() < px(2.),
        "a menu opened by right-click sits at the pointer: menu {menu:?}, pointer {position:?}"
    );
    // The menu hangs to the right of the pointer, so the next message can still be
    // right-clicked near its left edge.
    let next = rendered(&mut visual, leak(body_selector(27))).expect("the message is drawn");
    right_click_at(&mut visual, point(next.left() + px(4.), next.center().y));
    // A user message's entries are Copy, Edit, Fork and Raw.
    choose_from_menu(&mut visual, 1);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("message 27"));
    keys(&mut visual, "e");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("message 27"),
        "the right-clicked message has the focus once the menu closes"
    );
}

#[gpui::test]
async fn the_menu_keys_work_from_a_message_button_and_leave_text_fields_alone(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "tab tab");

    keys(&mut visual, "shift-f10");
    assert!(menu_is_open(&mut visual));
    keys(&mut visual, "escape");
    activate_focused(&mut visual);
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("Answer"),
        "Escape gives the focus back to the Copy button"
    );

    activate_window(&mut visual);
    keys(&mut visual, "shift-f10");
    visual.deactivate_window();
    visual.run_until_parked();
    assert!(
        menu_is_open(&mut visual),
        "another window being active changes nothing"
    );
    activate_window(&mut visual);
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    assert!(
        !menu_is_open(&mut visual),
        "a menu does not stay open once the focus has left it"
    );

    focus_message(&mut visual, 1);
    keys(&mut visual, "e");
    draw_again(&mut visual);
    for opener in ["shift-f10", "menu"] {
        keys(&mut visual, opener);
        assert!(!menu_is_open(&mut visual), "{opener} in the editor");
    }
    let editor = rendered(&mut visual, EDITOR_SELECTOR).expect("the editor is drawn");
    right_click_at(&mut visual, editor.center());
    assert!(!menu_is_open(&mut visual), "right-click in the editor");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
}

#[gpui::test]
async fn escape_closes_a_streaming_messages_menu_before_it_stops_the_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();
    focus_message(&mut visual, 1);

    // The streaming reply's only entry is Copy, which a second Down wraps around to.
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Partial"));

    keys(&mut visual, "shift-f10");
    keys(&mut visual, "escape");
    assert!(!menu_is_open(&mut visual));
    assert!(
        rendered(&mut visual, STOP_SELECTOR).is_some(),
        "the reply is still streaming"
    );

    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Go", "Partial"]);
}

#[gpui::test]
async fn the_menu_of_a_row_that_goes_away_closes_and_leaves_the_list_focused(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    assert!(menu_is_open(&mut visual));

    // Stopped without a key or a click, either of which would reach the menu first.
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    chat.update(&mut visual, |chat, cx| chat.stop_generation(cx));
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    assert!(!menu_is_open(&mut visual));
    keys(&mut visual, "down");
    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
}

/// Makes the window the active one, which GPUI needs before it reports focus changes to
/// listeners. The drawer and the row menu both close through such a listener.
fn activate_window(visual: &mut VisualTestContext) {
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
}

#[gpui::test]
async fn the_command_drawer_takes_the_keys_of_a_focused_message_and_escape_closes_it_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    activate_window(&mut visual);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    forget_clipboard(&mut visual);

    open_drawer_with_keys(&view, &mut visual);
    keys(&mut visual, "shift-f10");
    type_into_focus(&mut visual, "c");
    assert!(!menu_is_open(&mut visual));
    assert_eq!(clipboard_text(&mut visual), None, "nothing was copied");
    assert!(drawer_commands(&view, &visual).contains(&"/clear"));

    keys(&mut visual, "escape");
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert!(
        rendered(&mut visual, STOP_SELECTOR).is_some(),
        "the first Escape only closes the drawer"
    );
    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    focus_message(&mut visual, 1);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert!(!is_generating(&view, &visual));
}

#[gpui::test]
async fn an_open_message_menu_gives_way_to_the_command_drawer_and_to_a_chip_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    activate_window(&mut visual);

    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    open_drawer_with_keys(&view, &mut visual);
    assert!(!menu_is_open(&mut visual));
    type_into_focus(&mut visual, "lib");
    assert_eq!(drawer_commands(&view, &visual), ["/library"]);
    keys(&mut visual, "escape");
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));

    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    assert!(!menu_is_open(&mut visual));
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    forget_clipboard(&mut visual);
    type_into_focus(&mut visual, "c");
    assert_eq!(clipboard_text(&mut visual), None, "nothing was copied");
    keys(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(!menu_is_open(&mut visual));
}

#[gpui::test]
async fn an_open_chip_menu_gives_way_to_the_command_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));

    open_drawer_with_keys(&view, &mut visual);

    assert_eq!(open_menu(&view, &visual), None);
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));
    assert!(rendered(&mut visual, leak(character_option_selector(None))).is_none());
    type_into_focus(&mut visual, "lib");
    assert_eq!(drawer_commands(&view, &visual), ["/library"]);
}

#[gpui::test]
async fn a_right_clicked_message_takes_over_from_the_command_drawer_and_a_chip_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    activate_window(&mut visual);

    open_drawer_with_keys(&view, &mut visual);
    right_click(&mut visual, leak(body_selector(0)));
    assert!(!drawer_open(&view, &visual));
    choose_from_menu(&mut visual, 1);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Question"));

    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    forget_clipboard(&mut visual);
    right_click(&mut visual, leak(body_selector(0)));
    assert_eq!(open_menu(&view, &visual), None);
    choose_from_menu(&mut visual, 1);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Question"));
}

#[gpui::test]
async fn keyboard_rename_keeps_focus_and_delete_asks_before_removing_the_session(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Original name", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.simulate_keystrokes("down f2");
    assert!(is_renaming(&view, &visual));
    visual.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    visual.simulate_input("Renamed session");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(listed_names(&view, &visual), ["Renamed session"]);
    assert!(!is_renaming(&view, &visual));
    visual.simulate_keystrokes("delete");
    visual.run_until_parked();
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(listed_names(&view, &visual), ["Renamed session"]);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(listed_names(&view, &visual), ["Renamed session"]);
    keys(&mut visual, "delete");
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(listed_names(&view, &visual).is_empty());
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[2]);
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(
            view.read(cx)
                .chat()
                .read(cx)
                .composer_focus(cx)
                .is_focused(window)
        );
    });
}

#[gpui::test]
async fn keyboard_message_cursor_keeps_its_row_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages = vec![(Role::User, "A message to navigate"); 40];
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("down");
    visual.run_until_parked();
    let viewport = rendered(&mut visual, MESSAGE_LIST_SELECTOR).expect("messages are visible");
    let first = rendered(&mut visual, leak(message_selector(0))).expect("first message is drawn");
    assert!(first.top() >= viewport.top() && first.bottom() <= viewport.bottom());
    visual.simulate_keystrokes(&"down ".repeat(39));
    visual.run_until_parked();
    let last = rendered(&mut visual, leak(message_selector(39))).expect("last message is drawn");
    assert!(last.top() >= viewport.top() && last.bottom() <= viewport.bottom());
}

const WIDE_WINDOW: f32 = 1200.;
const NARROW_WINDOW: f32 = 780.;
const ADA_SLUG: &str = "ada-lovelace";
const BOB_SLUG: &str = "bob-builder";
const CHARLES_SLUG: &str = "charles";

const ANNOTATED_ADA_CARD: &str = r#"{
    "name": "Ada Lovelace",
    "description": "The model-facing definition.",
    "creator_notes": "A **pioneer** of computing.",
    "personality": "",
    "scenario": "",
    "first_mes": "Good day. Shall we *compute*?",
    "mes_example": ""
}"#;

/// Ada (annotated, in two chats), Bob (no About, no first message, in none) and the persona
/// Charles (in one chat). Returns the id of a session of Ada's.
fn library_startup() -> (Startup, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    import_card(&db, BOB_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    let template = adamantine_core::preset::ContextPreset::default();
    let id = sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: ADA_SLUG,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
        &template,
    )
    .expect("a session is created");
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: ADA_SLUG,
            persona: Some(CHARLES_SLUG),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
        &template,
    )
    .expect("a session is created");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id)
}

fn many_characters_startup(count: usize) -> Startup {
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for index in 0..count {
        let card = adamantine_core::character::CharacterCard {
            name: format!("Card {index:03}"),
            ..Default::default()
        };
        db.insert_character(&format!("card-{index:03}"), &card)
            .expect("the card is stored");
    }
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

fn character_card(slug: &str) -> &'static str {
    leak(card_selector(Kind::Character, slug))
}

fn library(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<Library> {
    view.read_with(visual, |view, _| view.library().cloned())
        .expect("the Library is open")
}

/// The Library reads on the GUI's tokio runtime as soon as it opens, and a read can finish
/// before the test first waits for it. The test executor accepts that wake only if parking was
/// already allowed, so call this before anything that opens the Library.
fn allow_library_reads(visual: &VisualTestContext) {
    visual.executor().allow_parking();
}

/// Opens the Library from the composer of a window `width` wide and waits for it to load.
fn open_library(
    cx: &mut TestAppContext,
    startup: Startup,
    width: f32,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let (window, view) = open_app_with(cx, Config::default(), startup);
    cx.simulate_window_resize(window.into(), size(px(width), px(720.)));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    allow_library_reads(&visual);
    submit(&mut visual, "/library");
    let library = library(&view, &visual);
    wait_until(&mut visual, |visual| {
        library.read_with(visual, |library, _| library.is_loaded())
    });
    settle_stored_work(&mut visual);
    (window, view, visual)
}

fn card_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.card_labels())
}

fn selected_card(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| {
        library.selected_slug().map(str::to_owned)
    })
}

fn keys(visual: &mut VisualTestContext, keystrokes: &str) {
    press(visual, keystrokes);
}

fn type_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_input(text);
    visual.run_until_parked();
}

fn library_has_focus(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let library = library(view, visual);
    visual.update(|window, cx| {
        library
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    })
}

fn primary_enter() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

fn filter_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    }
}

#[gpui::test]
async fn library_opens_on_its_filter_traps_tab_and_returns_focus_on_escape(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());

    type_text(&mut visual, "bob");
    assert_eq!(card_labels(&view, &visual), ["Bob Builder, In 0 sessions"]);

    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(
        dialog_open(&mut visual),
        "Enter in the filter keeps the Library open"
    );

    for key in ["tab", "shift-tab"] {
        for press in 0..8 {
            keys(&mut visual, key);
            assert!(
                library_has_focus(&view, &mut visual),
                "{key} number {press} left the Library"
            );
        }
    }

    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    let composer = view.read_with(&visual, |view, cx| view.chat().read(cx).composer_focus(cx));
    assert!(visual.update(|window, _| composer.is_focused(window)));
}

#[gpui::test]
async fn library_close_button_closes_and_the_library_opens_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    assert!(!dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));

    submit(&mut visual, "/library");
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
}

#[gpui::test]
async fn library_rail_switches_kinds_with_arrows_and_shows_an_empty_kind(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_library(cx, many_characters_startup(1), WIDE_WINDOW);
    assert!(rendered(&mut visual, leak(rail_selector(Kind::Character))).is_some());
    assert!(rendered(&mut visual, leak(rail_selector(Kind::Persona))).is_some());
    type_text(&mut visual, "card");

    keys(&mut visual, "shift-tab down");
    assert!(
        rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some(),
        "no personas are stored"
    );
    assert!(card_labels(&view, &visual).is_empty());

    keys(&mut visual, "down");
    assert_eq!(preset_names(&view, &visual), ["Default"]);
    keys(&mut visual, "down up up");
    assert_eq!(card_labels(&view, &visual), ["Card 000, In 0 sessions"]);
    assert!(rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_none());
}

#[gpui::test]
async fn library_opens_with_the_cursor_on_the_first_card_and_shows_its_about(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let about = |view: &Entity<AppView>, visual: &VisualTestContext| {
        library(view, visual).read_with(visual, |library, _| library.about())
    };

    assert_eq!(selected_card(&view, &visual).as_deref(), Some(ADA_SLUG));
    assert_eq!(
        about(&view, &visual),
        Some("A **pioneer** of computing.".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_some());

    type_text(&mut visual, "bob");
    assert_eq!(selected_card(&view, &visual).as_deref(), Some(BOB_SLUG));
    type_text(&mut visual, "zzz");
    assert_eq!(selected_card(&view, &visual), None);
    assert_eq!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR), None);

    click(&mut visual, leak(rail_selector(Kind::Persona)));
    assert_eq!(selected_card(&view, &visual).as_deref(), Some(CHARLES_SLUG));
    assert_eq!(
        about(&view, &visual),
        Some("An inventor of engines.".to_owned())
    );

    show_presets(&mut visual);
    assert_eq!(
        selected_preset(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
}

#[gpui::test]
async fn library_rail_keeps_every_kind_name_on_one_line(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let heights = [Kind::Character, Kind::Persona, Kind::SamplingPreset].map(|kind| {
        bounds_of(&mut visual, leak(rail_selector(kind)))
            .size
            .height
    });

    assert_eq!(heights, [heights[0]; 3]);
}

fn rail_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.rail_labels())
}

#[gpui::test]
async fn library_rail_shows_each_kinds_count(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    assert_eq!(
        rail_labels(&view, &visual),
        ["Characters, 2", "Personas, 1", "Sampling presets, 1"]
    );
    for kind in [Kind::Character, Kind::Persona, Kind::SamplingPreset] {
        let entry = bounds_of(&mut visual, leak(rail_selector(kind)));
        let count = bounds_of(&mut visual, leak(rail_count_selector(kind)));
        assert!(entry.contains(&count.center()), "{kind:?}");
    }

    type_text(&mut visual, "bob");
    assert_eq!(rail_labels(&view, &visual)[0], "Characters, 2");

    show_presets(&mut visual);
    click(&mut visual, PRESET_DUPLICATE_SELECTOR);
    assert_eq!(rail_labels(&view, &visual)[2], "Sampling presets, 2");

    // The cursor is on the copy.
    click(&mut visual, PRESET_DELETE_SELECTOR);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(rail_labels(&view, &visual)[2], "Sampling presets, 1");
}

/// How many different places Tab visits before it comes round again. A control that can be
/// used, added anywhere, is one more of them; a switched-off one is not counted.
fn tab_stop_count(visual: &mut VisualTestContext) -> usize {
    let mut visited = Vec::new();
    loop {
        keys(visual, "tab");
        let focused = visual
            .update(|window, cx| window.focused(cx))
            .expect("Tab focuses something");
        if visited.contains(&focused) {
            return visited.len();
        }
        visited.push(focused);
        assert!(visited.len() < 40, "Tab never came round");
    }
}

#[gpui::test]
async fn library_toolbar_names_the_kind_and_offers_import_for_cards_and_new_for_presets(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    for (kind, placeholder, creates) in [
        (Kind::Character, "Filter characters", false),
        (Kind::Persona, "Filter personas", false),
        (Kind::SamplingPreset, "Filter sampling presets", true),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        assert_eq!(
            library(&view, &visual).read_with(&visual, |library, _| library.filter_label()),
            placeholder
        );
        assert_eq!(
            rendered(&mut visual, LIBRARY_NEW_SELECTOR).is_some(),
            creates,
            "{kind:?}"
        );
        assert_eq!(
            rendered(&mut visual, LIBRARY_IMPORT_SELECTOR).is_some(),
            !creates,
            "{kind:?}"
        );
    }
}

#[gpui::test]
async fn an_empty_library_kind_without_new_shows_only_its_message(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_library(cx, many_characters_startup(1), WIDE_WINDOW);

    click(&mut visual, leak(rail_selector(Kind::Persona)));

    assert!(rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some());
    for selector in [LIBRARY_NEW_SELECTOR, EMPTY_NEW_SELECTOR] {
        assert_eq!(rendered(&mut visual, selector), None, "{selector}");
    }
    assert_eq!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR), None);
    // The filter, the toolbar's Import, the rail and Close: the empty space offers no import of
    // its own.
    assert_eq!(tab_stop_count(&mut visual), 4);
}

#[gpui::test]
async fn an_empty_library_kind_with_new_offers_it_in_place_of_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    drop(set_up_plaintext(&dir).expect("plaintext database is created"));
    // An empty sampling list requires a fixture that bypasses the database invariant.
    rusqlite::Connection::open(dir.join("data.db"))
        .expect("the database opens")
        .execute_batch("DROP TRIGGER keep_default_sampling_preset; DELETE FROM sampling_presets;")
        .expect("the presets are removed");
    let startup = launch::acquire(&Target::explicit(&dir));
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    show_presets(&mut visual);
    wait_until(&mut visual, |visual| {
        rendered(visual, LIBRARY_EMPTY_SELECTOR).is_some()
    });

    let empty = bounds_of(&mut visual, LIBRARY_EMPTY_SELECTOR);
    let create = bounds_of(&mut visual, EMPTY_NEW_SELECTOR);
    assert!(empty.contains(&create.center()));
    // The filter, the toolbar's New, the empty space's New, the rail and Close.
    assert_eq!(tab_stop_count(&mut visual), 5);
    click(&mut visual, EMPTY_NEW_SELECTOR);
    assert!(editor_breadcrumb(&view, &visual).is_some());
}

#[gpui::test]
async fn a_library_filter_with_no_match_is_not_an_empty_kind(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_library(cx, many_characters_startup(1), WIDE_WINDOW);

    type_text(&mut visual, "zzz");

    assert!(rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, EMPTY_NEW_SELECTOR), None);
}

/// The background of the quad painted exactly over `area` in the last frame.
fn fill_of(visual: &mut VisualTestContext, area: Bounds<Pixels>) -> Option<Background> {
    visual.update(|window, _| {
        let area = area.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == area)
            .map(|quad| quad.background)
    })
}

#[gpui::test]
async fn the_change_picture_button_stands_out_from_the_detail_panel_in_both_themes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        set_theme_mode(cx, window, &view, mode);
        draw_again(&mut visual);
        let panel = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
        let button = bounds_of(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
        let panel = fill_of(&mut visual, panel).expect("the panel is filled");
        let button = fill_of(&mut visual, button).expect("the button is filled");
        assert_ne!(button, panel, "{mode:?}");
    }
}

#[gpui::test]
async fn the_card_grids_focus_ring_has_the_inputs_rounded_corners(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, leak(card_selector(Kind::Character, ADA_SLUG)));

    let card = bounds_of(&mut visual, leak(card_selector(Kind::Character, ADA_SLUG)));
    let (ring, radius) = visual.update(|_, cx| (Theme::global(cx).ring, Theme::global(cx).radius));
    let corners = visual.update(|window, _| {
        let card = card.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.border_color == ring && quad.bounds.union(&card) == quad.bounds)
            .map(|quad| quad.corner_radii.top_left)
            .collect::<Vec<_>>()
    });
    let radius = visual.update(|window, _| radius.scale(window.scale_factor()));
    assert!(!corners.is_empty(), "the focused grid draws its ring");
    assert!(
        corners.iter().all(|&corner| corner == radius),
        "{corners:?}"
    );
}

#[gpui::test]
async fn library_details_offer_actions_only_for_sampling_presets(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let preset_actions = [
        PRESET_EDIT_SELECTOR,
        PRESET_DUPLICATE_SELECTOR,
        PRESET_DELETE_SELECTOR,
    ];

    for kind in [Kind::Character, Kind::Persona] {
        click(&mut visual, leak(rail_selector(kind)));
        let detail = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
        let change_picture = bounds_of(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
        assert!(detail.contains(&change_picture.center()), "{kind:?}");
        for selector in preset_actions {
            assert_eq!(
                rendered(&mut visual, selector),
                None,
                "{selector} for {kind:?}"
            );
        }
        // The filter, Import, the rail, Close, the grid and Change picture: a card cannot be
        // edited, duplicated or deleted from its details.
        assert_eq!(tab_stop_count(&mut visual), 6, "{kind:?}");
    }

    show_presets(&mut visual);
    let detail = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
    for selector in preset_actions {
        let action = bounds_of(&mut visual, selector);
        assert!(detail.contains(&action.center()), "{selector}");
        assert!(
            action.top() > detail.center().y,
            "{selector} ends the panel"
        );
    }
    assert_eq!(rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR), None);
}

#[gpui::test]
async fn library_draws_objects_as_the_shared_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let at_cursor = bounds_of(&mut visual, character_card(ADA_SLUG));
    let at_rest = bounds_of(&mut visual, character_card(BOB_SLUG));

    assert_eq!(at_cursor.size, size(px(92.), px(152.)));
    assert_eq!(at_rest.size, size(px(90.), px(150.)));
}

#[gpui::test]
async fn library_details_show_the_chat_count_about_and_first_message(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    assert_eq!(
        card_labels(&view, &visual),
        ["Ada Lovelace, In 2 sessions", "Bob Builder, In 0 sessions"]
    );

    let detail = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("the detail panel shows");
    let card = rendered(&mut visual, character_card(ADA_SLUG)).expect("the grid stays beside it");
    assert!(detail.left() >= card.right());
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("A **pioneer** of computing.".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_some());

    click(&mut visual, character_card(BOB_SLUG));
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("No description".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_none());

    click(&mut visual, leak(rail_selector(Kind::Persona)));
    assert_eq!(card_labels(&view, &visual), ["Charles, In 1 session"]);
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("An inventor of engines.".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_none());
}

/// A tag kept as written wraps in the Library's detail panel as the same text written out does,
/// where the toolkit would shrink it to the panel's width.
#[gpui::test]
async fn a_long_tag_kept_as_written_wraps_in_the_library_details(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let tag = r#"<custom-element data-attribute="a-rather-long-attribute-value" data-other="another-rather-long-attribute-value" data-third="yet-another-attribute-value">"#;
    let card = |name: &str, first_message: String| {
        serde_json::json!({"name": name, "description": "d", "first_mes": first_message})
            .to_string()
    };
    let db = stored_database();
    let kept = import_card(&db, &card("Kept", format!("Before {tag} after")));
    let written = import_card(
        &db,
        &card(
            "Written",
            format!("Before {} after", tag.replace('<', "&lt;")),
        ),
    );
    drop(db);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let first_message_height = |visual: &mut VisualTestContext, slug: &str| {
        click(visual, character_card(slug));
        rendered(visual, LIBRARY_FIRST_MESSAGE_SELECTOR)
            .expect("the first message shows")
            .size
            .height
    };

    let kept = first_message_height(&mut visual, &kept);
    let written = first_message_height(&mut visual, &written);

    assert_near(kept, written.as_f32(), "the tag wraps");
}

#[gpui::test]
async fn library_grid_is_virtualized_reflows_and_follows_the_arrow_keys(cx: &mut TestAppContext) {
    const CARDS: usize = 120;
    let _data_dir = isolated_data_dir();
    let (window, view, mut visual) = open_library(cx, many_characters_startup(CARDS), WIDE_WINDOW);
    let columns = |visual: &mut VisualTestContext| {
        let top = rendered(visual, character_card("card-000"))
            .expect("the first card is drawn")
            .top();
        (0..10)
            .filter(|index| {
                rendered(visual, character_card(&format!("card-{index:03}")))
                    .is_some_and(|card| card.top() == top)
            })
            .count()
    };
    let last = character_card("card-119");
    assert!(
        rendered(&mut visual, last).is_none(),
        "off-screen cards are not drawn"
    );

    let mut widths = Vec::new();
    for width in [WIDE_WINDOW, 900.] {
        visual.simulate_window_resize(window.into(), size(px(width), px(720.)));
        visual.run_until_parked();
        widths.push(columns(&mut visual));
    }
    assert!(widths[0] > widths[1], "columns reflow: {widths:?}");
    let per_row = widths[1];

    // From the filter, past Import…, to the grid.
    keys(&mut visual, "tab tab");
    assert_eq!(selected_card(&view, &visual).as_deref(), Some("card-000"));
    keys(&mut visual, "right down");
    assert_eq!(
        selected_card(&view, &visual),
        Some(format!("card-{:03}", per_row + 1))
    );
    keys(&mut visual, "up left left up");
    assert_eq!(selected_card(&view, &visual).as_deref(), Some("card-000"));

    for _ in 0..CARDS.div_ceil(per_row) {
        keys(&mut visual, "down");
    }
    for _ in 1..per_row {
        keys(&mut visual, "right");
    }
    assert_eq!(selected_card(&view, &visual).as_deref(), Some("card-119"));
    assert!(
        rendered(&mut visual, last).is_some(),
        "the cursor stays in view"
    );
    assert!(rendered(&mut visual, character_card("card-000")).is_none());
}

#[gpui::test]
async fn library_narrow_layout_opens_details_with_enter_and_goes_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    type_text(&mut visual, "bUiL");
    assert!(rendered(&mut visual, character_card(BOB_SLUG)).is_some());
    assert!(rendered(&mut visual, character_card(ADA_SLUG)).is_none());

    keys(&mut visual, "tab tab right");
    assert!(
        rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_none(),
        "moving the cursor keeps the grid"
    );
    press_enter(&mut visual);
    visual.run_until_parked();
    let detail = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("Enter opens the details");
    let modal = rendered(&mut visual, LIBRARY_SELECTOR).expect("the Library is open");
    assert!(detail.size.width > modal.size.width * 0.9);
    assert!(rendered(&mut visual, character_card(BOB_SLUG)).is_none());

    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, character_card(BOB_SLUG)).is_some(),
        "Back holds focus, so Enter activates it"
    );
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_none());

    press_enter(&mut visual);
    visual.run_until_parked();
    click(&mut visual, LIBRARY_BACK_SELECTOR);
    assert!(rendered(&mut visual, character_card(BOB_SLUG)).is_some());

    press_enter(&mut visual);
    visual.run_until_parked();
    keys(&mut visual, "escape");
    assert!(
        dialog_open(&mut visual),
        "Escape closes the detail view first"
    );
    assert!(rendered(&mut visual, character_card(BOB_SLUG)).is_some());
    assert_eq!(selected_card(&view, &visual).as_deref(), Some(BOB_SLUG));

    press_enter(&mut visual);
    visual.run_until_parked();
    keys(&mut visual, filter_shortcut());
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_none());
    type_text(&mut visual, "x");
    assert!(
        card_labels(&view, &visual).is_empty(),
        "the filter has focus"
    );

    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn library_filter_shortcut_works_from_the_grid_and_a_widened_detail_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    keys(&mut visual, "tab right");
    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "ada");
    assert_eq!(card_labels(&view, &visual), ["Ada Lovelace, In 2 sessions"]);

    keys(&mut visual, "tab right");
    press_enter(&mut visual);
    visual.run_until_parked();
    visual.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    visual.run_until_parked();
    assert!(rendered(&mut visual, character_card(ADA_SLUG)).is_some());
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    assert!(rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_none());
    assert!(
        library_has_focus(&view, &mut visual),
        "focus survives the removal of Back"
    );
    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "x");
    assert!(card_labels(&view, &visual).is_empty());
}

#[gpui::test]
async fn a_library_card_has_no_menu_and_ignores_the_keys_that_change_presets(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let cards = card_labels(&view, &visual);

    right_click(&mut visual, character_card(ADA_SLUG));
    assert_eq!(preset_menu(&view, &visual), None);
    click(&mut visual, character_card(ADA_SLUG));
    for key in ["shift-f10", "f2", "delete", DUPLICATE_ITEM_KEYS] {
        press(&mut visual, key);
        settle_stored_work(&mut visual);

        assert_eq!(preset_menu(&view, &visual), None, "{key}");
        assert_eq!(
            rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
            None,
            "{key}"
        );
        assert_eq!(card_labels(&view, &visual), cards, "{key}");
        assert_eq!(stored_preset_names(), ["Default"], "{key}");
    }
}

#[gpui::test]
async fn the_library_filter_keeps_its_room_in_the_smallest_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    for (kind, beside) in [
        (Kind::Character, LIBRARY_IMPORT_SELECTOR),
        (Kind::Persona, LIBRARY_IMPORT_SELECTOR),
        (Kind::SamplingPreset, LIBRARY_NEW_SELECTOR),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        let modal = bounds_of(&mut visual, LIBRARY_SELECTOR);
        let filter = bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR);
        let button = bounds_of(&mut visual, beside);
        assert!(filter.size.width >= px(160.), "{kind:?}: {filter:?}");
        assert_eq!(button.left() - filter.right(), px(8.), "{kind:?}");
        assert!(modal.contains(&filter.origin), "{kind:?}");
        assert!(modal.contains(&button.bottom_right()), "{kind:?}");
    }

    click(&mut visual, leak(rail_selector(Kind::Character)));
    click(&mut visual, LIBRARY_FILTER_SELECTOR);
    type_text(&mut visual, "bob");
    assert_eq!(card_labels(&view, &visual), ["Bob Builder, In 0 sessions"]);
}

/// Clicks Change picture and answers the native file dialog with `choice`.
fn choose_picture(visual: &mut VisualTestContext, choice: Option<&std::path::Path>) {
    click(visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    let choice = choice.map(|path| vec![path.to_path_buf()]);
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        choice
    });
    visual.run_until_parked();
}

fn library_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    kind: Kind,
    slug: &str,
) -> Option<Vec<u8>> {
    library(view, visual).read_with(visual, |library, _| {
        library.picture(kind, slug).map(|image| image.bytes.clone())
    })
}

fn chip_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    kind: ChipKind,
    slug: &str,
) -> Option<Vec<u8>> {
    chips_value(view, visual, |chips| {
        chips.picture(kind, slug).map(|image| image.bytes.clone())
    })
}

fn sidebar_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    session_id: &str,
) -> Option<Vec<u8>> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .picture(session_id)
            .map(|image| image.bytes.clone())
    })
}

fn picture_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| {
        library.picture_error().map(str::to_owned)
    })
}

#[gpui::test]
async fn library_change_picture_updates_every_portrait_of_a_character(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, session_id) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, character_card(ADA_SLUG));
    let stored = |view: &Entity<AppView>, visual: &VisualTestContext| {
        view.read_with(visual, |view, _| {
            adamantine_app::characters::character_picture(
                view.database().expect("the database is open"),
                ADA_SLUG,
            )
            .expect("the picture is read")
        })
    };

    choose_picture(&mut visual, None);
    assert_eq!(stored(&view, &visual), None, "cancelling stores nothing");

    let sources: [&[u8]; 2] = [
        include_bytes!("../../cli/tests/fixtures/ada-card.png"),
        include_bytes!("../../../packaging/icons/dev.wsquarepa.Adamantine-256.png"),
    ];
    let mut previous = None;
    for (index, source) in sources.into_iter().enumerate() {
        let path = data_dir.path().join(format!("picture-{index}.png"));
        std::fs::write(&path, source).expect("the picture file is written");
        choose_picture(&mut visual, Some(&path));
        wait_until(&mut visual, |visual| {
            let shown = library_picture(&view, visual, Kind::Character, ADA_SLUG);
            shown.is_some() && shown != previous
        });

        let png = stored(&view, &visual).expect("a picture is stored");
        assert_eq!(
            library_picture(&view, &visual, Kind::Character, ADA_SLUG).as_ref(),
            Some(&png)
        );
        assert_eq!(
            sidebar_picture(&view, &visual, &session_id).as_ref(),
            Some(&png)
        );
        assert_eq!(
            chip_picture(&view, &visual, ChipKind::Character, ADA_SLUG).as_ref(),
            Some(&png)
        );
        assert_eq!(selected_card(&view, &visual).as_deref(), Some(ADA_SLUG));
        previous = Some(png);
    }

    let rejected: [(&str, &[u8], &str); 3] = [
        (
            "animation.gif",
            b"GIF89a",
            "Could not use animation.gif: this is not a PNG, JPEG, or WebP picture.",
        ),
        (
            "notes.png",
            b"not a picture",
            "Could not use notes.png: this is not a PNG, JPEG, or WebP picture.",
        ),
        (
            "torn.png",
            b"\x89PNG\r\n\x1a\n",
            "Could not use torn.png: the picture could not be read, as it may be damaged or too \
             large. Choose a PNG, JPEG, or WebP picture.",
        ),
    ];
    for (name, bytes, expected) in rejected {
        let path = data_dir.path().join(name);
        std::fs::write(&path, bytes).expect("the file is written");
        choose_picture(&mut visual, Some(&path));
        wait_until(&mut visual, |visual| {
            picture_error(&view, visual).is_some_and(|error| error.contains(name))
        });
        assert_eq!(picture_error(&view, &visual).as_deref(), Some(expected));
        assert!(rendered(&mut visual, LIBRARY_PICTURE_ERROR_SELECTOR).is_some());
        assert_eq!(stored(&view, &visual), previous);
    }

    click(&mut visual, character_card(BOB_SLUG));
    assert_eq!(picture_error(&view, &visual), None);

    keys(&mut visual, "escape");
    submit(&mut visual, "/library");
    wait_until(&mut visual, |visual| {
        library(&view, visual).read_with(visual, |library, _| {
            library.picture(Kind::Character, ADA_SLUG).is_some()
        })
    });
    assert_eq!(
        library_picture(&view, &visual, Kind::Character, ADA_SLUG),
        previous,
        "a stored picture is shown when the Library opens again"
    );
}

#[gpui::test]
async fn library_change_picture_stores_a_persona_picture_that_is_shown_again(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    click(
        &mut visual,
        leak(card_selector(Kind::Persona, CHARLES_SLUG)),
    );
    let path = data_dir.path().join("charles.png");
    std::fs::write(
        &path,
        include_bytes!("../../../packaging/icons/dev.wsquarepa.Adamantine-256.png"),
    )
    .expect("the picture file is written");

    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(
        visual.did_prompt_for_paths(),
        "Change picture works from the keyboard"
    );
    visual.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    wait_until(&mut visual, |visual| {
        library_picture(&view, visual, Kind::Persona, CHARLES_SLUG).is_some()
    });
    let stored = view.read_with(&visual, |view, _| {
        adamantine_app::characters::persona_picture(
            view.database().expect("the database is open"),
            CHARLES_SLUG,
        )
        .expect("the picture is read")
    });
    assert_eq!(
        library_picture(&view, &visual, Kind::Persona, CHARLES_SLUG),
        stored
    );
    assert_eq!(
        chip_picture(&view, &visual, ChipKind::Persona, CHARLES_SLUG),
        stored
    );

    keys(&mut visual, "escape");
    submit(&mut visual, "/library");
    wait_until(&mut visual, |visual| {
        library(&view, visual).read_with(visual, |library, _| library.is_loaded())
    });
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    wait_until(&mut visual, |visual| {
        library_picture(&view, visual, Kind::Persona, CHARLES_SLUG) == stored
    });
}

#[gpui::test]
async fn library_does_not_read_a_picture_that_is_already_shown(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let picture = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    let (window, view) = open_app_with(cx, Config::default(), startup);
    cx.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        adamantine_app::characters::set_character_picture(db, ADA_SLUG, picture)
            .expect("the character picture is stored");
        adamantine_app::characters::set_persona_picture(db, CHARLES_SLUG, picture)
            .expect("the persona picture is stored");
    });
    new_blank_chat(&mut visual);
    let chip_pictures = [
        (Kind::Character, ChipKind::Character, ADA_SLUG),
        (Kind::Persona, ChipKind::Persona, CHARLES_SLUG),
    ]
    .map(|(kind, chip, slug)| {
        let shown = chips_value(&view, &visual, |chips| chips.picture(chip, slug).cloned())
            .expect("the chips have the picture");
        (kind, slug, shown)
    });
    // Bytes that change under the same content key show up only if they are read again.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch(
            "UPDATE characters SET picture_png = x'00' WHERE picture_png IS NOT NULL;
             UPDATE personas SET picture_png = x'00' WHERE picture_png IS NOT NULL;",
        )
        .expect("the bytes are replaced");

    focus_composer(&mut visual);
    submit(&mut visual, "/library");
    let opened = library(&view, &visual);
    wait_until(&mut visual, |visual| {
        opened.read_with(visual, |library, _| library.is_loaded())
    });

    for (kind, slug, chip_picture) in chip_pictures {
        click(&mut visual, leak(rail_selector(kind)));
        wait_until(&mut visual, |visual| {
            library_picture(&view, visual, kind, slug).is_some()
        });
        let shown = opened.read_with(&visual, |library, _| library.picture(kind, slug).cloned());
        assert!(
            shown.is_some_and(|shown| Arc::ptr_eq(&shown, &chip_picture)),
            "{slug}"
        );
    }
}

#[gpui::test]
async fn library_picture_failure_after_closing_is_a_toast_with_details(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let shown = capture_feedback(cx);
    click(&mut visual, character_card(ADA_SLUG));
    let path = data_dir.path().join("animation.gif");
    std::fs::write(&path, b"GIF89a").expect("the file is written");
    click(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    visual.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_text(&shown, "Could not change the picture");
    assert_eq!(chat_error(&view, &visual), None);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(&shown, "Could not change the picture", &["animation.gif"]);
}

#[gpui::test]
async fn library_details_of_another_card_start_at_the_top(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for slug in ["first", "second"] {
        let card = adamantine_core::character::CharacterCard {
            name: slug.to_owned(),
            first_mes: "A paragraph of the greeting.\n\n".repeat(60),
            ..Default::default()
        };
        db.insert_character(slug, &card)
            .expect("the card is stored");
    }
    drop(db);
    let (_window, _view, mut visual) =
        open_library(cx, launch::acquire(&Target::explicit(&dir)), WIDE_WINDOW);
    click(&mut visual, character_card("first"));
    let top = rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR)
        .expect("the details show")
        .top();

    let detail = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("the details show");
    visual.simulate_event(ScrollEvent {
        position: point(detail.center().x, top),
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    });
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR)
            .is_some_and(|button| button.top() < top),
        "the details scroll"
    );

    click(&mut visual, character_card("second"));
    assert_eq!(
        rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR).map(|button| button.top()),
        Some(top)
    );
}

/// Stores a sampling preset with the built-in parameters and this temperature.
fn store_preset(db: &Database, name: &str, temperature: f64) -> Uuid {
    let params = SamplingParams {
        temperature,
        ..SamplingParams::default()
    };
    sampling_presets::create(db, name, &params).expect("the preset is stored")
}

/// A plaintext start-up with one stored session and a preset "Creative" at temperature 1.3.
fn startup_with_preset() -> (Startup, String, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let creative = store_preset(&db, "Creative", 1.3);
    let session = adamantine_core::session::Session::default();
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session).expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id, creative)
}

fn stored_database() -> Database {
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
}

fn linked_preset(session_id: &str) -> Uuid {
    sampling_presets::for_session(&stored_database(), session_id)
        .expect("the session has a preset")
        .id
}

fn completion_temperatures(runtime: &Runtime, server: &MockServer) -> Vec<f64> {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).expect("the request body is JSON");
            body["temperature"]
                .as_f64()
                .expect("the temperature is a number")
        })
        .collect()
}

#[gpui::test]
async fn choosing_a_sampling_preset_relinks_the_session_from_the_next_request(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    send_message(&view, &mut visual, "first");

    submit(&mut visual, "/preset");
    click(&mut visual, sampling_option(creative));

    assert_eq!(linked_preset(&id), creative);
    send_message(&view, &mut visual, "second");
    assert_eq!(completion_temperatures(&runtime, &server), [0.8, 1.3]);
}

/// A retry asked for right after a preset is chosen, with nothing in between waiting for the
/// choice to be stored, is asked with that preset.
#[gpui::test]
async fn a_retry_asked_for_right_after_choosing_a_preset_is_asked_with_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    send_message(&view, &mut visual, "first");
    submit(&mut visual, "/preset");

    let option = rendered(&mut visual, sampling_option(creative)).expect("the option renders");
    visual.simulate_click(option.center(), Modifiers::none());
    submit(&mut visual, "/retry");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(linked_preset(&id), creative);
    assert_eq!(completion_temperatures(&runtime, &server), [0.8, 1.3]);
}

fn sampling_option(id: Uuid) -> &'static str {
    leak(sampling_option_selector(id))
}

#[gpui::test]
async fn the_sampling_chip_shows_the_sessions_preset_and_checks_only_its_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Default");

    for active in [DEFAULT_SAMPLING_PRESET_ID, creative] {
        click(&mut visual, SAMPLING_CHIP_SELECTOR);
        assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
        assert!(chevron_rendered(&mut visual, ChipKind::Sampling, true));
        let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
        for option in [DEFAULT_SAMPLING_PRESET_ID, creative] {
            let row = rendered(&mut visual, sampling_option(option)).expect("the row renders");
            assert_eq!(
                row.contains(&checked.center()),
                option == active,
                "{option} while {active} is active"
            );
        }
        click(&mut visual, sampling_option(creative));
        assert_eq!(open_menu(&view, &visual), None);
    }

    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Creative");
}

#[gpui::test]
async fn the_sampling_menu_fits_four_presets_and_opens_new_preset(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_preset();
    store_preset(&stored_database(), "Precise", 0.3);
    store_preset(&stored_database(), "Wild", 1.4);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    let heading = rendered(&mut visual, "SAMPLING PRESET").expect("the menu shows its heading");
    let chip = rendered(&mut visual, SAMPLING_CHIP_SELECTOR).expect("the chip renders");
    let row = rendered(&mut visual, sampling_option(DEFAULT_SAMPLING_PRESET_ID))
        .expect("the active preset renders");
    let check =
        rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("the active preset is checked");
    let footer = rendered(&mut visual, "sampling-new").expect("New preset is visible");
    assert_eq!(heading.size, size(px(310.), px(27.)));
    assert_eq!(row.size.height, px(48.));
    assert!(row.contains(&check.center()));
    assert_eq!(check.left(), row.left() + px(8.));
    assert_eq!(footer.right() + px(5.), chip.right());
    assert_eq!(footer.bottom() + px(5.) + px(9.), chip.top());
    assert_eq!(footer.bottom() - heading.top() + px(10.), px(277.));

    click(&mut visual, "sampling-new");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn the_sampling_chip_follows_the_persona_chip_and_chooses_by_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let creative = store_preset(&stored_database(), "Creative", 1.3);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    focus_composer(&mut visual);

    press(&mut visual, "tab tab tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));

    activate_focused(&mut visual);
    activate_focused(&mut visual);
    assert_eq!(
        linked_preset(&id),
        DEFAULT_SAMPLING_PRESET_ID,
        "nothing is highlighted yet"
    );
    type_into_focus(&mut visual, "default");
    assert!(
        rendered(&mut visual, sampling_option(creative)).is_some(),
        "the menu has no filter"
    );
    press(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(linked_preset(&id), creative);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
    press(&mut visual, "shift-tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));
}

#[gpui::test]
async fn the_sampling_chip_shows_each_sessions_own_preset(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(creative),
    );

    new_blank_chat(&mut visual);

    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Default");
    click_row(&mut visual, &first);
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Creative");
}

#[gpui::test]
async fn the_sampling_chip_never_shows_the_last_sessions_preset_for_the_next(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(creative),
    );
    new_blank_chat(&mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    let labels = Rc::new(RefCell::new(Vec::new()));
    let seen = labels.clone();
    let chips = composer_chips(&view, &visual);
    let opened = view.clone();
    let _observed = visual.update(|_, cx| {
        cx.observe(&chips, move |chips, cx| {
            let open = opened.read(cx).open_session_id().map(str::to_owned);
            let label = chips.read(cx).label(ChipKind::Sampling).to_string();
            seen.borrow_mut().push((open, label));
        })
    });

    click_row(&mut visual, &first);
    click_row(&mut visual, &second);

    let labels = labels.borrow();
    assert!(
        !labels.contains(&(Some(first.clone()), "Default".to_owned()))
            && !labels.contains(&(Some(second.clone()), "Creative".to_owned())),
        "{labels:?}"
    );
    assert_eq!(
        labels.last(),
        Some(&(Some(second.clone()), "Default".to_owned()))
    );
}

#[gpui::test]
async fn the_composer_controls_stay_inside_the_chat_at_the_minimum_window_width(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    store_preset(
        &stored_database(),
        "A sampling preset with a very long name",
        1.3,
    );
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    for selector in [
        CHARACTER_CHIP_SELECTOR,
        PERSONA_CHIP_SELECTOR,
        SAMPLING_CHIP_SELECTOR,
        SEND_SELECTOR,
    ] {
        let control = rendered(&mut visual, selector).expect("the control renders");
        assert!(
            control.left() >= chat.left() && control.right() <= chat.right(),
            "{selector} {control:?} leaves the chat {chat:?}"
        );
    }
}

#[gpui::test]
async fn a_preset_created_in_the_library_can_be_chosen_from_the_chip(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);

    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Warm");
    set_parameter(&mut visual, Parameter::Temperature, "1.7");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        preset_names(&view, &visual),
        ["Creative", "Default", "Warm"]
    );
    press(&mut visual, "escape");

    let stored = sampling_presets::list(&stored_database()).expect("presets are listed");
    let warm = stored
        .iter()
        .find(|preset| preset.name == "Warm")
        .expect("the preset is stored");
    assert_eq!(warm.params.temperature, 1.7);
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(warm.id),
    );
    assert_eq!(linked_preset(&id), warm.id);
}

fn show_presets(visual: &mut VisualTestContext) {
    click(visual, leak(rail_selector(Kind::SamplingPreset)));
}

fn set_parameter(visual: &mut VisualTestContext, parameter: Parameter, text: &str) {
    type_into(visual, parameter_selector(parameter), text);
}

fn preset_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.preset_names())
}

fn selected_preset(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, _| library.selected_preset())
}

fn preset_row(id: Uuid) -> &'static str {
    leak(preset_row_selector(id))
}

fn editor_breadcrumb(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, cx| library.breadcrumb(cx))
}

fn editor_value(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    parameter: Parameter,
) -> String {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library.sampling_editor().expect("the editor is open");
        editor.read(cx).value(parameter, cx)
    })
}

fn editor_name(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library.sampling_editor().expect("the editor is open");
        editor.read(cx).name(cx)
    })
}

fn editor_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library.sampling_editor().expect("the editor is open");
        editor.read(cx).error().map(str::to_owned)
    })
}

fn library_closed(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.library().is_none())
}

fn guard_open(visual: &mut VisualTestContext) -> bool {
    rendered(visual, UNSAVED_CANCEL_SELECTOR).is_some()
}

fn stored_preset(id: Uuid) -> adamantine_core::sampling::SamplingPreset {
    sampling_presets::get(&stored_database(), id).expect("the preset is stored")
}

fn stored_preset_names() -> Vec<String> {
    sampling_presets::list(&stored_database())
        .expect("presets are listed")
        .into_iter()
        .map(|preset| preset.name)
        .collect()
}

/// The Library on its Sampling presets, with Default and "Creative" stored and one session.
fn open_preset_library(
    cx: &mut TestAppContext,
    width: f32,
) -> (Entity<AppView>, VisualTestContext, String, Uuid) {
    let (startup, id, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, width);
    show_presets(&mut visual);
    (view, visual, id, creative)
}

/// Opens the editor on "Creative" from the list.
fn edit_from_list(visual: &mut VisualTestContext, id: Uuid) {
    click(visual, preset_row(id));
    press(visual, "enter");
}

#[gpui::test]
async fn the_preset_list_is_in_name_order_filtered_and_driven_by_the_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let beta = store_preset(&stored_database(), "beta", 0.5);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    assert_eq!(
        preset_names(&view, &visual),
        ["beta", "Creative", "Default"]
    );

    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "EAT");
    assert_eq!(preset_names(&view, &visual), ["Creative"]);
    press(&mut visual, "ctrl-a backspace");

    click(&mut visual, preset_row(beta));
    assert_eq!(selected_preset(&view, &visual), Some(beta));
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    press(&mut visual, "down");
    assert_eq!(selected_preset(&view, &visual), Some(creative));
    press(&mut visual, "down down");
    assert_eq!(
        selected_preset(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
    press(&mut visual, "up");

    activate_focused(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative")
    );
    assert_eq!(editor_name(&view, &visual), "Creative");
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "1.3");
    assert!(rendered(&mut visual, EDITOR_BACK_SELECTOR).is_some());
    assert_eq!(
        rendered(&mut visual, leak(rail_selector(Kind::SamplingPreset))),
        None,
        "the editor takes the whole modal"
    );
}

#[gpui::test]
async fn leaving_an_unchanged_draft_asks_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    for route in [EDITOR_BACK_SELECTOR, EDITOR_CANCEL_SELECTOR] {
        edit_from_list(&mut visual, creative);
        click(&mut visual, route);
        assert_eq!(editor_breadcrumb(&view, &visual), None, "{route}");
        assert!(!guard_open(&mut visual), "{route}");
    }
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "1.30");
    press(&mut visual, "escape");
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert!(!library_closed(&view, &visual));
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
}

#[gpui::test]
async fn an_edit_saved_in_the_library_is_used_by_the_next_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(creative),
    );
    submit(&mut visual, "/library");
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    click(&mut visual, PRESET_EDIT_SELECTOR);

    set_parameter(&mut visual, Parameter::Temperature, "0.3");
    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(selected_preset(&view, &visual), Some(creative));
    assert_eq!(stored_preset(creative).params.temperature, 0.3);
    press(&mut visual, "escape");
    send_message(&view, &mut visual, "hi");
    assert_eq!(completion_temperatures(&runtime, &server), [0.3]);
}

#[gpui::test]
async fn reset_to_defaults_restores_the_parameters_and_keeps_the_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);

    click(&mut visual, EDITOR_RESET_SELECTOR);

    assert_eq!(editor_name(&view, &visual), "Creative");
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "0.8");
    assert_eq!(
        stored_preset(creative).params.temperature,
        1.3,
        "nothing is stored until the draft is saved"
    );
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(stored_preset(creative).params, SamplingParams::default());
}

#[gpui::test]
async fn a_slider_moves_its_number(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);

    click(&mut visual, leak(slider_selector(Parameter::Temperature)));

    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "1");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(stored_preset(creative).params.temperature, 1.0);
}

#[gpui::test]
async fn a_draft_that_cannot_be_saved_stays_open_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, LIBRARY_NEW_SELECTOR);

    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("a sampling preset needs a name")
    );

    type_into_focus(&mut visual, "Creative");
    assert_eq!(editor_error(&view, &visual), None);
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("a sampling preset named \"Creative\" already exists")
    );

    set_parameter(&mut visual, Parameter::TopP, "lots");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Top P: \"lots\" is not a number")
    );
    set_parameter(&mut visual, Parameter::TopP, "4");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Top P: 4 is outside 0 to 1")
    );
    assert_eq!(editor_value(&view, &visual, Parameter::TopP), "4");
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
    assert_eq!(stored_preset(creative).params.temperature, 1.3);
}

#[gpui::test]
async fn renaming_a_preset_to_a_taken_name_is_refused_in_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, creative) = open_preset_library(cx, WIDE_WINDOW);
    sampling_presets::set_for_session(&stored_database(), &id, creative)
        .expect("the session is linked");
    click(&mut visual, preset_row(creative));

    press(&mut visual, "f2");
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Default");
    activate_focused(&mut visual);

    assert!(rendered(&mut visual, PRESET_RENAME_ERROR_SELECTOR).is_some());
    let refusal = library(&view, &visual).read_with(&visual, |library, _| {
        library.rename_error().map(str::to_owned)
    });
    assert_eq!(
        refusal.as_deref(),
        Some("a sampling preset named \"Default\" already exists")
    );
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(stored_preset(creative).name, "Creative");

    press(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, PRESET_RENAME_ERROR_SELECTOR), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "f2");
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Warm");
    activate_focused(&mut visual);

    assert_eq!(stored_preset(creative).name, "Warm");
    assert_eq!(preset_names(&view, &visual), ["Default", "Warm"]);
    assert_eq!(selected_preset(&view, &visual), Some(creative));
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Warm");
    press(&mut visual, "up");
    assert_eq!(
        selected_preset(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID),
        "the list has the keyboard again"
    );
}

#[derive(Clone, Copy, Debug)]
enum Route {
    Back,
    Cancel,
    Escape,
    CloseButton,
}

fn take_route(visual: &mut VisualTestContext, route: Route) {
    match route {
        Route::Back => click(visual, EDITOR_BACK_SELECTOR),
        Route::Cancel => click(visual, EDITOR_CANCEL_SELECTOR),
        Route::Escape => press(visual, "escape"),
        Route::CloseButton => click(visual, LIBRARY_CLOSE_SELECTOR),
    }
}

#[gpui::test]
async fn every_way_out_of_a_changed_draft_asks_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    for route in [
        Route::Back,
        Route::Cancel,
        Route::Escape,
        Route::CloseButton,
    ] {
        edit_from_list(&mut visual, creative);
        set_parameter(&mut visual, Parameter::Temperature, "0.1");

        take_route(&mut visual, route);
        assert!(guard_open(&mut visual), "{route:?}");

        activate_focused(&mut visual);
        assert!(!guard_open(&mut visual), "Cancel has the focus: {route:?}");
        assert_eq!(
            editor_value(&view, &visual, Parameter::Temperature),
            "0.1",
            "{route:?}"
        );

        take_route(&mut visual, route);
        press(&mut visual, "escape");
        assert!(!guard_open(&mut visual), "{route:?}");
        assert_eq!(
            editor_value(&view, &visual, Parameter::Temperature),
            "0.1",
            "{route:?}"
        );

        take_route(&mut visual, route);
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(stored_preset(creative).params.temperature, 1.3);
        if matches!(route, Route::CloseButton) {
            assert!(library_closed(&view, &visual));
            assert!(!dialog_open(&mut visual));
        } else {
            assert_eq!(editor_breadcrumb(&view, &visual), None, "{route:?}");
        }
    }
}

#[gpui::test]
async fn app_shortcuts_do_not_lead_out_of_a_changed_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    for keys in [OPEN_SETTINGS_KEYS, OPEN_COMMAND_DRAWER_KEYS] {
        press(&mut visual, keys);

        assert!(!guard_open(&mut visual), "{keys}");
        assert!(
            view.read_with(&visual, |view, _| view.settings_modal().is_none()),
            "{keys}"
        );
        assert!(!drawer_open(&view, &visual), "{keys}");
        assert_eq!(
            editor_value(&view, &visual, Parameter::Temperature),
            "0.1",
            "{keys}"
        );
    }
}

/// Takes a changed preset draft by the remembered-device toast, which is drawn over the Library
/// and opens Settings in place of every other dialog: cancels the guard once, then gives it
/// `answer`, and returns the names of the presets stored afterwards. A test goes this way once,
/// because after Settings has closed the headless toast no longer takes clicks over a Library.
fn leave_a_draft_by_the_toast(cx: &mut TestAppContext, answer: &'static str) -> Vec<String> {
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    submit(&mut visual, "/library");
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert!(guard_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    assert_eq!(editor_name(&view, &visual), "Terse");

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    click(&mut visual, answer);

    assert!(library_closed(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    submit(&mut visual, "/library");
    show_presets(&mut visual);
    preset_names(&view, &visual)
}

#[gpui::test]
async fn a_toast_way_to_settings_asks_about_a_changed_draft_and_can_discard_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();

    let stored = leave_a_draft_by_the_toast(cx, UNSAVED_DISCARD_SELECTOR);

    assert_eq!(stored, ["Default"]);
}

#[gpui::test]
async fn a_toast_way_to_settings_asks_about_a_changed_draft_and_can_save_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();

    let stored = leave_a_draft_by_the_toast(cx, UNSAVED_SAVE_SELECTOR);

    assert_eq!(stored, ["Default", "Terse"]);
}

#[gpui::test]
async fn saving_from_the_guard_stores_the_draft_and_goes_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert_eq!(stored_preset(creative).params.temperature, 0.1);
    assert!(library_closed(&view, &visual));
    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn a_save_from_the_guard_that_is_refused_keeps_the_editor(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    type_into_focus(&mut visual, "Default");

    click(&mut visual, EDITOR_BACK_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert!(!guard_open(&mut visual));
    assert!(editor_error(&view, &visual).is_some_and(|error| error.contains("already exists")),);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn closing_the_window_over_a_changed_draft_asks_before_it_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    assert!(!visual.simulate_close());
    visual.run_until_parked();
    assert!(guard_open(&mut visual));
    assert!(
        !visual.simulate_close(),
        "a second request asks nothing new"
    );
    visual.run_until_parked();
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    assert!(!guard_open(&mut visual));
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "0.1");

    assert!(!visual.simulate_close());
    visual.run_until_parked();
    let backups = adamantine_config::data_dir()
        .join("backups")
        .join("index.json");
    assert!(!backups.exists(), "nothing has closed yet");
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert_eq!(stored_preset(creative).params.temperature, 0.1);
    wait_until(&mut visual, |_| backups.exists());
}

#[gpui::test]
async fn deleting_a_preset_in_use_names_the_sessions_that_move_to_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, first, creative) = startup_with_preset();
    let (_window, view, mut visual) = {
        let mut db = stored_database();
        let second = adamantine_core::session::generate_session_id();
        db.insert_session(&second, &adamantine_core::session::Session::default())
            .expect("session is stored");
        for session in [&first, &second] {
            sampling_presets::set_for_session(&db, session, creative)
                .expect("the session is linked");
        }
        drop(db);
        open_library(cx, startup, WIDE_WINDOW)
    };
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));

    press(&mut visual, "delete");

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete preset",
            body: "Delete the sampling preset \"Creative\"? Used by 2 sessions; they move to \
                   Default. This cannot be undone."
                .into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        stored_preset(creative).name,
        "Creative",
        "Cancel has the focus"
    );

    click(&mut visual, PRESET_DELETE_SELECTOR);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_preset_names(), ["Default"]);
    assert_eq!(linked_preset(&first), DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(preset_names(&view, &visual), ["Default"]);
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Default");
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn the_preset_details_icon_buttons_have_tooltips(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    for (preset, button, tooltip) in [
        (creative, PRESET_DUPLICATE_SELECTOR, "Duplicate"),
        (creative, PRESET_DELETE_SELECTOR, "Delete"),
        (
            DEFAULT_SAMPLING_PRESET_ID,
            PRESET_DELETE_SELECTOR,
            "The Default preset cannot be deleted",
        ),
    ] {
        click(&mut visual, preset_row(preset));
        assert_eq!(rendered(&mut visual, tooltip), None, "{tooltip}");

        hover(&mut visual, button);
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();

        assert!(rendered(&mut visual, tooltip).is_some(), "{tooltip}");
    }
}

#[gpui::test]
async fn the_default_preset_cannot_be_deleted(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(DEFAULT_SAMPLING_PRESET_ID));

    press(&mut visual, "delete");

    let note = library(&view, &visual).read_with(&visual, |library, _| {
        library.preset_note().map(str::to_owned)
    });
    assert_eq!(
        note.as_deref(),
        Some("The Default preset cannot be deleted")
    );
    assert_eq!(rendered(&mut visual, CONFIRM_CANCEL_SELECTOR), None);
    click(&mut visual, PRESET_DELETE_SELECTOR);
    assert_eq!(rendered(&mut visual, CONFIRM_CANCEL_SELECTOR), None);
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
}

fn preset_menu(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, cx| library.preset_menu(cx))
}

fn right_click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = rendered(visual, selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"))
        .center();
    visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
async fn each_preset_row_has_a_context_menu_by_pointer_and_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    right_click(&mut visual, preset_row(creative));
    assert_eq!(preset_menu(&view, &visual), Some(creative));
    assert_eq!(selected_preset(&view, &visual), Some(creative));
    press(&mut visual, "escape");
    assert_eq!(preset_menu(&view, &visual), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "shift-f10");
    assert_eq!(preset_menu(&view, &visual), Some(creative));
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    assert_eq!(preset_menu(&view, &visual), None);
    assert_eq!(
        stored_preset_names(),
        ["Creative", "Creative copy", "Default"]
    );

    right_click(&mut visual, preset_row(creative));
    press(&mut visual, "down down");
    activate_focused(&mut visual);
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Renamed");
    activate_focused(&mut visual);
    assert_eq!(stored_preset(creative).name, "Renamed");

    right_click(&mut visual, preset_row(creative));
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Renamed")
    );
    press(&mut visual, "escape");

    right_click(&mut visual, preset_row(creative));
    press(&mut visual, "up");
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_preset_menu_opened_by_key_sits_at_its_row_and_closes_when_the_focus_leaves(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    activate_window(&mut visual);
    click(&mut visual, preset_row(creative));

    press(&mut visual, "shift-f10");

    let row = rendered(&mut visual, preset_row(creative)).expect("the row is drawn");
    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("the shared row menu is open");
    assert!(
        (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
        "menu {menu:?}, row {row:?}"
    );

    press(&mut visual, filter_shortcut());

    assert_eq!(preset_menu(&view, &visual), None);
    assert!(!menu_is_open(&mut visual));
}

#[gpui::test]
async fn the_new_and_duplicate_keys_work_from_the_filter(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    press(&mut visual, filter_shortcut());

    press(&mut visual, DUPLICATE_ITEM_KEYS);

    assert_eq!(
        preset_names(&view, &visual),
        ["Creative", "Creative copy", "Default"]
    );
    let copy = selected_preset(&view, &visual).expect("the copy is selected");
    assert_eq!(stored_preset(copy).params.temperature, 1.3);

    press(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn a_duplicate_asked_for_again_before_it_is_stored_makes_one_copy(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));

    press(
        &mut visual,
        &format!("{DUPLICATE_ITEM_KEYS} {DUPLICATE_ITEM_KEYS}"),
    );

    assert_eq!(
        preset_names(&view, &visual),
        ["Creative", "Creative copy", "Default"]
    );
}

const PRESET_WORK_BUSY: &str =
    "Another change to the sampling presets is under way. Try again once it ends.";

/// Presses `keystrokes` without waiting for the preset work they start.
fn press_unsettled(visual: &mut VisualTestContext, keystrokes: &str) {
    visual.simulate_keystrokes(keystrokes);
    visual.run_until_parked();
}

#[gpui::test]
async fn a_rename_or_save_asked_for_while_a_duplicate_is_stored_says_it_must_wait(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
    assert!(view.read_with(&visual, |view, _| view.sampling_presets_busy()));

    press_unsettled(&mut visual, "f2 ctrl-a");
    type_into_focus(&mut visual, "Warm");
    press_unsettled(&mut visual, "enter");
    let refusal = library(&view, &visual).read_with(&visual, |library, _| {
        library.rename_error().map(str::to_owned)
    });
    assert_eq!(refusal.as_deref(), Some(PRESET_WORK_BUSY));
    press_unsettled(&mut visual, "escape enter");
    assert_eq!(editor_name(&view, &visual), "Creative");
    press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some(PRESET_WORK_BUSY)
    );

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert_eq!(
        stored_preset_names(),
        ["Creative", "Creative copy", "Default"]
    );
    assert_eq!(
        editor_name(&view, &visual),
        "Creative",
        "the editor stays open"
    );
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        None,
        "a save once it ends goes through"
    );
}

#[gpui::test]
async fn a_narrow_library_shows_a_presets_details_before_its_editor(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, NARROW_WINDOW);
    assert_eq!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR), None);

    click(&mut visual, preset_row(creative));
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    click(&mut visual, PRESET_EDIT_SELECTOR);

    assert_eq!(editor_name(&view, &visual), "Creative");
}

#[gpui::test]
async fn going_back_from_a_presets_details_returns_the_focus_to_the_preset_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, NARROW_WINDOW);

    for way in ["enter", "click", "escape"] {
        click(&mut visual, preset_row(creative));
        assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
        match way {
            "enter" => activate_focused(&mut visual),
            "click" => click(&mut visual, LIBRARY_BACK_SELECTOR),
            _ => press(&mut visual, "escape"),
        }
        assert_eq!(
            rendered(&mut visual, LIBRARY_DETAIL_SELECTOR),
            None,
            "{way}"
        );

        press(&mut visual, "down");

        assert_eq!(
            selected_preset(&view, &visual),
            Some(DEFAULT_SAMPLING_PRESET_ID),
            "after {way} the arrows move through the presets"
        );
    }
}

#[gpui::test]
async fn widening_a_presets_details_with_back_focused_returns_the_focus_to_the_preset_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));

    visual.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    visual.run_until_parked();
    press(&mut visual, "down");

    assert_eq!(
        selected_preset(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
}

/// Opens the Sampling preset chip's menu and clicks `selector` in it.
fn from_sampling_menu(visual: &mut VisualTestContext, selector: String) {
    allow_library_reads(visual);
    click(visual, SAMPLING_CHIP_SELECTOR);
    click(visual, leak(selector));
}

fn back_in_the_chat(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    library_closed(view, visual)
        && !dialog_open(visual)
        && chip_focused(view, visual, ChipKind::Sampling)
}

#[gpui::test]
async fn editing_from_the_chip_opens_the_editor_and_save_or_cancel_returns_to_the_chat(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative")
    );
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(
        linked_preset(&id),
        DEFAULT_SAMPLING_PRESET_ID,
        "editing a preset does not choose it"
    );
    set_parameter(&mut visual, Parameter::Temperature, "0.4");
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    assert!(back_in_the_chat(&view, &mut visual));
    assert_eq!(stored_preset(creative).params.temperature, 0.4);

    from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_chat(&view, &mut visual));
}

#[gpui::test]
async fn a_changed_draft_opened_from_the_chip_is_guarded_on_the_way_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for answer in [UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR] {
        from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));
        set_parameter(&mut visual, Parameter::Temperature, "0.2");
        press(&mut visual, "escape");
        assert!(guard_open(&mut visual));

        click(&mut visual, answer);

        assert!(library_closed(&view, &visual), "{answer}");
        assert!(!dialog_open(&mut visual), "{answer}");
    }
    assert_eq!(stored_preset(creative).params.temperature, 0.2);
}

#[gpui::test]
async fn back_from_an_editor_opened_from_the_chip_shows_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));
    let library = library(&view, &visual);
    wait_until(&mut visual, |visual| {
        library.read_with(visual, |library, _| library.is_loaded())
    });

    click(&mut visual, EDITOR_BACK_SELECTOR);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(preset_names(&view, &visual), ["Creative", "Default"]);
    assert_eq!(selected_preset(&view, &visual), Some(creative));
}

#[gpui::test]
async fn duplicating_from_the_chip_stores_nothing_until_the_copy_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    from_sampling_menu(&mut visual, format!("sampling-duplicate-{creative}"));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative copy")
    );
    assert_eq!(editor_name(&view, &visual), "Creative copy");
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "1.3");
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_chat(&view, &mut visual));
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);

    from_sampling_menu(&mut visual, format!("sampling-duplicate-{creative}"));
    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert!(back_in_the_chat(&view, &mut visual));
    let stored = sampling_presets::list(&stored_database()).expect("presets are listed");
    let copy = stored
        .iter()
        .find(|preset| preset.name == "Creative copy")
        .expect("the copy is stored");
    assert_eq!(copy.params, stored_preset(creative).params);
    assert_eq!(stored.len(), 3);
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
}

#[gpui::test]
async fn a_new_preset_from_the_chip_returns_to_the_chat_when_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    from_sampling_menu(&mut visual, "sampling-new".to_owned());

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
    type_into_focus(&mut visual, "Terse");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert!(back_in_the_chat(&view, &mut visual));
    assert_eq!(stored_preset_names(), ["Creative", "Default", "Terse"]);
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    let offered = chips_value(&view, &visual, |chips| {
        chips.sampling().expect("presets are listed").presets.len()
    });
    assert_eq!(offered, 3);
}

#[gpui::test]
async fn the_sampling_menu_edits_duplicates_and_creates_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    for (keystrokes, title) in [
        ("f2", "Creative"),
        (DUPLICATE_ITEM_KEYS, "Creative copy"),
        (NEW_ITEM_KEYS, "New preset"),
    ] {
        click(&mut visual, SAMPLING_CHIP_SELECTOR);
        press(&mut visual, "down");

        press(&mut visual, keystrokes);

        assert_eq!(
            editor_breadcrumb(&view, &visual),
            Some(format!("Library / Sampling presets / {title}")),
            "{keystrokes}"
        );
        press(&mut visual, "escape");
        assert!(back_in_the_chat(&view, &mut visual), "{keystrokes}");
    }
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
}

#[gpui::test]
async fn enter_on_a_row_action_reached_by_tab_runs_it_without_choosing_a_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    press(&mut visual, "down tab");

    activate_focused(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative")
    );
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
}

#[gpui::test]
async fn enter_on_new_preset_reached_by_tab_opens_the_editor_without_choosing_a_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    // Past Edit and Duplicate of both presets.
    press(&mut visual, "down tab tab tab tab tab");

    activate_focused(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
}

#[gpui::test]
async fn the_row_actions_of_the_sampling_menu_have_tooltips(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    for (action, tooltip) in [
        (sampling_edit_selector(creative), "Edit"),
        (sampling_duplicate_selector(creative), "Duplicate"),
    ] {
        let action = leak(action);
        let button = rendered(&mut visual, action).expect("the action renders");
        assert_eq!(button.size, size(px(26.), px(26.)), "{action}");

        hover(&mut visual, action);
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();

        assert!(rendered(&mut visual, tooltip).is_some(), "{tooltip}");
    }
}

#[gpui::test]
async fn a_long_sampling_menu_scrolls_inside_and_keeps_new_preset_in_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_preset();
    let stored: Vec<Uuid> = (0..12)
        .map(|number| store_preset(&stored_database(), &format!("Preset {number:02}"), 0.5))
        .collect();
    let last = *stored.last().expect("presets are stored");
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    let heading = rendered(&mut visual, "SAMPLING PRESET").expect("the heading renders");
    let footer = rendered(&mut visual, SAMPLING_NEW_SELECTOR).expect("the footer renders");
    assert!(heading.top() >= px(0.), "{heading:?}");
    assert!(footer.bottom() <= px(MIN_WINDOW_HEIGHT), "{footer:?}");
    assert_eq!(footer.size.height, px(35.));
    let hidden = rendered(&mut visual, sampling_option(last)).expect("the row is laid out");
    assert!(hidden.top() >= footer.top(), "{hidden:?} {footer:?}");

    press(&mut visual, "up");

    let shown = rendered(&mut visual, sampling_option(last)).expect("the row is laid out");
    assert!(
        shown.top() >= heading.bottom() && shown.bottom() <= footer.top(),
        "the highlighted row scrolls into view: {shown:?}"
    );
    assert_eq!(
        rendered(&mut visual, SAMPLING_NEW_SELECTOR),
        Some(footer),
        "only the rows scroll"
    );
}

#[gpui::test]
async fn the_filter_shortcut_leaves_an_open_editor_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);

    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "!");
    assert_eq!(editor_name(&view, &visual), "Creative!");
    press(&mut visual, "escape");

    assert!(guard_open(&mut visual));
}

#[gpui::test]
async fn the_library_keeps_the_keyboard_after_the_detail_panel_deletes_a_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let db = stored_database();
    let basic = sampling_presets::create(&db, "Basic", &SamplingParams::default())
        .expect("the first preset is stored");
    drop(db);
    let (_, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    click(&mut visual, PRESET_DELETE_SELECTOR);

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(preset_names(&view, &visual), ["Basic", "Default"]);
    assert_eq!(
        selected_preset(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
    press(&mut visual, "up");
    assert_eq!(selected_preset(&view, &visual), Some(basic));
    press(&mut visual, "down");
    click(&mut visual, PRESET_EDIT_SELECTOR);
    assert_eq!(editor_name(&view, &visual), "Default");
    press(&mut visual, "escape");
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
}

const DANA_SLUG: &str = "dana";

/// Ada (annotated), Bob, the personas Charles and Dana, the sampling preset "Warm" and one open
/// session. Returns that session's id and Warm's.
fn wizard_startup() -> (Startup, String, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    import_card(&db, BOB_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    import_persona(&db, "Dana", "A reader.");
    let warm = sampling_presets::create(&db, "Warm", &SamplingParams::default())
        .expect("the preset is stored");
    let id = sessions_store::create_session(&mut db).expect("a session is created");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id, warm)
}

/// The wizard fixture opened with `default_persona` in the saved config.
fn open_wizard_app(
    cx: &mut TestAppContext,
    default_persona: Option<&str>,
) -> (Entity<AppView>, VisualTestContext, String, Uuid) {
    let (startup, first, warm) = wizard_startup();
    adamantine_config::save(&Config {
        default_persona: default_persona.map(str::to_owned),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, visual) = open_visual_app_with(cx, startup);
    (view, visual, first, warm)
}

fn wizard(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<NewChatWizard> {
    view.read_with(visual, |view, _| view.new_chat_wizard().cloned())
        .expect("the new-chat wizard is open")
}

fn wizard_is_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.new_chat_wizard().is_some())
}

fn wizard_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&NewChatWizard) -> T,
) -> T {
    wizard(view, visual).read_with(visual, |wizard, _| read(wizard))
}

/// Runs `/new` from the composer and waits for the wizard to load its choices.
fn open_wizard(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    // GPUI tells focus listeners nothing while a window is inactive.
    activate_window(visual);
    allow_library_reads(visual);
    submit(visual, "/new");
    wait_until(visual, |visual| wizard_is_open(view, visual));
    let wizard = wizard(view, visual);
    wait_until(visual, |visual| {
        wizard.read_with(visual, |wizard, _| wizard.is_loaded())
    });
}

/// Starts a chat with the character through the wizard, keeping what it preselects.
fn new_chat_with(view: &Entity<AppView>, visual: &mut VisualTestContext, slug: &str) {
    open_wizard(view, visual);
    click(visual, leak(new_chat_card_selector(slug)));
    for _ in 0..3 {
        keys(visual, primary_enter());
    }
    assert!(!wizard_is_open(view, visual), "the wizard finished");
}

fn announced(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    wizard_value(view, visual, NewChatWizard::announcement)
}

fn wizard_cards(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    wizard_value(view, visual, NewChatWizard::card_labels)
}

fn chosen_character(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard| {
        wizard.chosen_character().map(str::to_owned)
    })
}

fn wizard_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard| wizard.note().map(str::to_owned))
}

fn wizard_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard| wizard.error().map(str::to_owned))
}

fn chosen_persona(view: &Entity<AppView>, visual: &VisualTestContext) -> PersonaPick {
    wizard_value(view, visual, |wizard| wizard.persona().clone())
}

fn persona_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    wizard(view, visual).read_with(visual, |wizard, cx| wizard.persona_labels(cx))
}

fn wizard_summary(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, NewChatWizard::summary)
}

fn chosen_preset(view: &Entity<AppView>, visual: &VisualTestContext) -> Uuid {
    wizard_value(view, visual, NewChatWizard::sampling_preset)
}

#[gpui::test]
async fn slash_new_opens_the_wizard_on_its_filter_and_escape_returns_to_the_composer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, None);

    open_wizard(&view, &mut visual);

    assert!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR).is_some());
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(composer_text(&view, &visual), "");
    type_text(&mut visual, "bUiL");
    assert_eq!(wizard_cards(&view, &visual), ["Bob Builder, In 0 sessions"]);
    for key in ["tab", "shift-tab"] {
        for press in 0..8 {
            keys(&mut visual, key);
            let wizard = wizard(&view, &visual);
            let inside = visual.update(|window, cx| {
                wizard
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            });
            assert!(inside, "{key} number {press} left the wizard");
        }
    }

    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), Some(first));
}

#[gpui::test]
async fn new_run_from_the_command_drawer_opens_the_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, None);
    // Up front, because the update check started at launch can finish at any point.
    allow_library_reads(&visual);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "new");
    assert_eq!(drawer_commands(&view, &visual)[0], "/new");
    assert!(rendered(&mut visual, leak(drawer_row_selector("/new"))).is_some());

    press_enter(&mut visual);
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    let wizard = wizard(&view, &visual);
    wait_until(&mut visual, |visual| {
        wizard.read_with(visual, |wizard, _| wizard.is_loaded())
    });
    type_text(&mut visual, "bUiL");
    assert_eq!(wizard_cards(&view, &visual), ["Bob Builder, In 0 sessions"]);
    assert_eq!(composer_text(&view, &visual), "");

    keys(&mut visual, "escape");

    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), Some(first));
}

#[gpui::test]
async fn the_command_drawer_stays_closed_while_the_wizard_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);

    assert_drawer_stays_closed(&view, &mut visual);
    type_text(&mut visual, "/");

    assert!(!drawer_open(&view, &visual));
    assert!(
        wizard_cards(&view, &visual).is_empty(),
        "the slash went into the filter, which no name matches"
    );
    assert_eq!(composer_text(&view, &visual), "");
    keys(&mut visual, "backspace");
    keys(&mut visual, "tab");
    assert_drawer_stays_closed(&view, &mut visual);
    type_text(&mut visual, "/");
    assert!(!drawer_open(&view, &visual), "from the grid too");
    assert!(wizard_is_open(&view, &visual));
}

#[gpui::test]
async fn the_wizard_is_finished_by_keyboard_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, warm) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);

    type_text(&mut visual, "ada");
    keys(&mut visual, "tab right space");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(ADA_SLUG));
    keys(&mut visual, primary_enter());

    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    assert_eq!(
        persona_labels(&view, &visual),
        ["No persona", "Charles, default", "Dana"]
    );
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(CHARLES_SLUG.to_owned())
    );
    keys(&mut visual, "tab right");
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(CHARLES_SLUG.to_owned()),
        "arrows move the cursor without picking"
    );
    keys(&mut visual, "space");
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(DANA_SLUG.to_owned())
    );
    keys(&mut visual, "left space");
    keys(&mut visual, primary_enter());

    assert_eq!(announced(&view, &visual), "Step 3 of 3");
    assert!(rendered(&mut visual, WIZARD_SUMMARY_SELECTOR).is_some());
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Creating a session with Ada Lovelace as Charles")
    );
    assert_eq!(chosen_preset(&view, &visual), DEFAULT_SAMPLING_PRESET_ID);
    keys(&mut visual, "enter down enter");
    assert_eq!(chosen_preset(&view, &visual), warm);
    keys(&mut visual, primary_enter());

    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(stored_sessions().len(), 2);
    assert_eq!(
        stored_roles(&created),
        (Some(ADA_SLUG.to_owned()), Some(CHARLES_SLUG.to_owned()))
    );
    assert_eq!(linked_preset(&created), warm);
    assert_eq!(
        stored_messages(&created),
        [(Role::Assistant, "Good day. Shall we *compute*?".to_owned())]
    );
    assert_eq!(
        chat_shows(&view, &visual),
        Some(("Ada Lovelace".to_owned(), 1))
    );
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn the_wizard_is_finished_by_mouse(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, warm) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);

    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    click(
        &mut visual,
        leak(new_chat_persona_selector(Some(DANA_SLUG))),
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 3 of 3");
    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        new_chat_preset_selector(warm),
    );
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Creating a session with Ada Lovelace as Dana")
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(
        stored_roles(&created),
        (Some(ADA_SLUG.to_owned()), Some(DANA_SLUG.to_owned()))
    );
    assert_eq!(linked_preset(&created), warm);
    assert_eq!(
        shown_messages(&view, &visual),
        [(Role::Assistant, "Good day. Shall we *compute*?".to_owned())]
    );
}

#[gpui::test]
async fn new_preset_in_the_wizard_opens_the_editor_over_it_and_chooses_the_saved_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, leak(new_chat_persona_selector(None)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        WIZARD_NEW_PRESET_SELECTOR.to_owned(),
    );

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::sampling_preset),
        DEFAULT_SAMPLING_PRESET_ID
    );
    type_into_focus(&mut visual, "Terse");
    press(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| library_closed(&view, visual));
    let terse = sampling_presets::list(&stored_database())
        .expect("presets are listed")
        .into_iter()
        .find(|preset| preset.name == "Terse")
        .expect("the new preset is stored")
        .id;
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::sampling_preset),
        terse
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(linked_preset(&created), terse);
}

#[gpui::test]
async fn the_wizard_opens_describing_the_first_character_with_the_filter_focused(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);

    open_wizard(&view, &mut visual);

    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::about).as_deref(),
        Some("A **pioneer** of computing.")
    );
    assert!(rendered(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR).is_some());
    assert_eq!(chosen_character(&view, &visual), None);

    type_text(&mut visual, "bob");

    assert_eq!(wizard_cards(&view, &visual), ["Bob Builder, In 0 sessions"]);
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::about).as_deref(),
        Some("No description"),
        "the panel follows what the filter lists first"
    );

    type_text(&mut visual, "zz");

    assert_eq!(wizard_value(&view, &visual, NewChatWizard::about), None);
}

#[gpui::test]
async fn the_wizard_side_panel_shows_about_and_the_first_message_of_the_card_at_the_cursor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let about = |view: &Entity<AppView>, visual: &VisualTestContext| {
        wizard_value(view, visual, NewChatWizard::about)
    };

    keys(&mut visual, "tab");

    assert_eq!(
        about(&view, &visual).as_deref(),
        Some("A **pioneer** of computing.")
    );
    let panel = rendered(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR).expect("the sample shows");
    let card = rendered(&mut visual, leak(new_chat_card_selector(ADA_SLUG)))
        .expect("the grid stays beside it");
    assert!(panel.left() >= card.right());
    assert_eq!(chosen_character(&view, &visual), None);

    keys(&mut visual, "right");

    assert_eq!(about(&view, &visual).as_deref(), Some("No description"));
    assert_eq!(rendered(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR), None);
}

#[gpui::test]
async fn the_wizard_details_show_unsupported_tags_literally(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    let db = stored_database();
    import_card(
        &db,
        r#"{
            "name": "Aaron",
            "description": "The model-facing definition.",
            "creator_notes": "Knows <sample>*much*</sample>.",
            "first_mes": "<think>\nplan\n</think>"
        }"#,
    );
    import_persona(&db, "Abe", "Says <aside-note>hello</aside-note>.");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_wizard(&view, &mut visual);
    let shown = |view: &Entity<AppView>, visual: &VisualTestContext| {
        wizard(view, visual).read_with(visual, |wizard, cx| wizard.detail_rendered_text(cx))
    };

    keys(&mut visual, "tab");

    assert_eq!(
        shown(&view, &visual),
        ["Knows <sample>much</sample>.", "<think>\nplan\n</think>"]
    );

    keys(&mut visual, "space");
    keys(&mut visual, primary_enter());
    keys(&mut visual, "tab right");

    assert_eq!(
        shown(&view, &visual),
        ["Says <aside-note>hello</aside-note>."]
    );
}

#[gpui::test]
async fn focusing_a_wizard_grid_with_the_mouse_leaves_its_cursor_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let card = bounds_of(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    let below_the_cards = point(card.center().x, card.bottom() + px(60.));

    visual.simulate_click(below_the_cards, Modifiers::none());
    visual.run_until_parked();
    keys(&mut visual, "right");

    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::about).as_deref(),
        Some("A **pioneer** of computing."),
        "the press focused the grid, whose first move starts on the first card"
    );
}

#[gpui::test]
async fn the_wizard_grid_loads_the_pictures_of_its_cards(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    adamantine_app::characters::set_character_picture(
        &stored_database(),
        ADA_SLUG,
        include_bytes!("../../cli/tests/fixtures/ada-card.png"),
    )
    .expect("the picture is stored");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    open_wizard(&view, &mut visual);

    let wizard = wizard(&view, &visual);
    wait_until(&mut visual, |visual| {
        wizard.read_with(visual, |wizard, _| wizard.picture(ADA_SLUG).is_some())
    });
    assert!(wizard.read_with(&visual, |wizard, _| wizard.picture(BOB_SLUG).is_none()));
}

#[gpui::test]
async fn the_wizard_draws_characters_as_cards_and_badges_the_picked_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let ada = leak(new_chat_card_selector(ADA_SLUG));
    let rest = bounds_of(&mut visual, ada);
    let neighbour = bounds_of(&mut visual, leak(new_chat_card_selector(BOB_SLUG)));
    assert_eq!(rest.size, size(px(104.), px(150.)));
    assert_eq!(neighbour.left() - rest.right(), px(12.));
    assert_eq!(rendered(&mut visual, PICKED_BADGE_SELECTOR), None);

    click(&mut visual, ada);

    let picked = bounds_of(&mut visual, ada);
    assert_eq!(picked.size, size(px(104.), px(152.)));
    let badge = bounds_of(&mut visual, PICKED_BADGE_SELECTOR);
    assert_eq!(badge.size, size(px(20.), px(20.)));
    assert_eq!(badge.top() - picked.top(), px(6.));
    assert_eq!(picked.right() - badge.right(), px(6.));

    keys(&mut visual, "right");

    let focused = bounds_of(&mut visual, leak(new_chat_card_selector(BOB_SLUG)));
    assert_eq!(focused.size, size(px(104.), px(152.)), "the cursor shows");
    let badge = bounds_of(&mut visual, PICKED_BADGE_SELECTOR);
    assert!(
        badge.right() < focused.left(),
        "the badge stays on the picked card"
    );
}

#[gpui::test]
async fn the_wizard_is_laid_out_header_picker_detail_panel_and_footer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);

    let dialog = bounds_of(&mut visual, NEW_CHAT_WIZARD_SELECTOR);
    let header = bounds_of(&mut visual, WIZARD_HEADER_SELECTOR);
    let close = bounds_of(&mut visual, WIZARD_CLOSE_SELECTOR);
    let search = bounds_of(&mut visual, WIZARD_FILTER_SELECTOR);
    let card = bounds_of(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    let detail = bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR);
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    let next = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    let summary = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);

    assert_eq!(dialog.size, size(px(778.), px(538.)), "inside the border");
    assert_eq!(header.size.height, px(57.));
    assert_eq!(close.size, size(px(32.), px(32.)));
    assert_eq!(header.right() - close.right(), px(16.));
    assert_eq!(close.top() - header.top(), px(12.));
    assert_eq!(search.size, size(px(466.), px(32.)));
    assert_eq!(search.left() - dialog.left(), px(16.));
    assert_eq!(search.top() - header.bottom(), px(16.));
    assert_eq!(card.left(), search.left());
    assert_eq!(card.top() - search.bottom(), px(12.));
    assert_eq!(detail.size, size(px(280.), px(424.)));
    assert_eq!(detail.right(), dialog.right());
    assert_eq!(detail.top(), header.bottom());
    assert_eq!(footer.size.height, px(57.));
    assert_eq!(footer.top(), detail.bottom());
    assert_eq!(next.size.height, px(32.));
    assert_eq!(footer.right() - next.right(), px(16.));
    assert_eq!(summary.left() - footer.left(), px(16.));
    assert_eq!(rendered(&mut visual, WIZARD_BACK_SELECTOR), None);

    click(&mut visual, WIZARD_CLOSE_SELECTOR);

    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
}

#[gpui::test]
async fn the_persona_step_shows_cards_with_a_search_and_a_description(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());
    let about = |view: &Entity<AppView>, visual: &VisualTestContext| {
        wizard_value(view, visual, NewChatWizard::about)
    };
    let without = leak(new_chat_persona_selector(None));
    let charles = leak(new_chat_persona_selector(Some(CHARLES_SLUG)));

    assert_eq!(wizard_summary(&view, &visual).as_deref(), Some("Charles"));
    assert_eq!(
        about(&view, &visual).as_deref(),
        Some("An inventor of engines."),
        "the picked persona is described before the cursor is anywhere"
    );
    let rest = bounds_of(&mut visual, without);
    let picked = bounds_of(&mut visual, charles);
    assert_eq!(rest.size, size(px(104.), px(150.)));
    assert_eq!(picked.size, size(px(104.), px(152.)));
    assert_eq!(picked.left() - rest.right(), px(12.));
    let badge = bounds_of(&mut visual, PICKED_BADGE_SELECTOR);
    assert_eq!(picked.right() - badge.right(), px(6.));
    let search = bounds_of(&mut visual, WIZARD_FILTER_SELECTOR);
    assert_eq!(search.size, size(px(466.), px(32.)));
    assert_eq!(rest.left(), search.left());
    assert_eq!(rest.top() - search.bottom(), px(12.));
    let detail = bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR);
    assert_eq!(detail.size, size(px(280.), px(424.)));
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    let back = bounds_of(&mut visual, WIZARD_BACK_SELECTOR);
    let summary = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);
    let next = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(back.left() - footer.left(), px(16.));
    assert_eq!(next.left() - summary.right(), px(8.));

    type_text(&mut visual, "dAn");
    assert_eq!(persona_labels(&view, &visual), ["Dana"]);
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(CHARLES_SLUG.to_owned())
    );

    keys(&mut visual, "tab");
    assert_eq!(about(&view, &visual).as_deref(), Some("A reader."));

    keys(&mut visual, filter_shortcut());
    keys(&mut visual, "backspace backspace backspace");
    assert_eq!(
        persona_labels(&view, &visual),
        ["No persona", "Charles, default", "Dana"]
    );

    click(&mut visual, without);
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("No persona")
    );
}

#[gpui::test]
async fn space_places_the_persona_cursor_before_picking_a_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());
    let card = bounds_of(&mut visual, leak(new_chat_persona_selector(None)));
    let below_the_cards = point(card.center().x, card.bottom() + px(60.));
    visual.simulate_click(below_the_cards, Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::about).as_deref(),
        Some("An inventor of engines.")
    );

    keys(&mut visual, "space");

    assert_eq!(wizard_value(&view, &visual, NewChatWizard::about), None);
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(CHARLES_SLUG.to_owned())
    );

    keys(&mut visual, "space");

    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
}

#[gpui::test]
async fn finalize_for_one_character_holds_the_sampling_preset_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    let dialog = bounds_of(&mut visual, NEW_CHAT_WIZARD_SELECTOR);
    let preset = bounds_of(&mut visual, WIZARD_PRESET_SELECTOR);
    assert_eq!(preset.size, size(px(240.), px(32.)));
    assert_eq!(preset.left() - dialog.left(), px(20.));
    // The select's own box, which is the only thing painted over exactly its wrapper's area.
    assert!(
        fill_of(&mut visual, preset).is_some(),
        "the select fills its wrapper"
    );
    assert_eq!(rendered(&mut visual, WIZARD_DETAIL_SELECTOR), None);
    assert_eq!(rendered(&mut visual, WIZARD_FILTER_SELECTOR), None);
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    let back = bounds_of(&mut visual, WIZARD_BACK_SELECTOR);
    let summary = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);
    let create = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(summary.left() - back.right(), px(8.));
    assert_eq!(footer.right() - create.right(), px(16.));
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Creating a session with Ada Lovelace as Charles")
    );
}

#[gpui::test]
async fn a_second_character_is_not_added_and_the_wizard_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let ada = leak(new_chat_card_selector(ADA_SLUG));
    let bob = leak(new_chat_card_selector(BOB_SLUG));
    let note = Some("Group chats are not available yet".to_owned());
    let one_selected = Some("1 character selected".to_owned());
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a character to continue")
    );
    click(&mut visual, ada);
    assert_eq!(wizard_note(&view, &visual), None);
    assert_eq!(wizard_summary(&view, &visual), one_selected);
    assert!(rendered(&mut visual, WIZARD_SUMMARY_SELECTOR).is_some());

    click(&mut visual, bob);

    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(ADA_SLUG));
    assert_eq!(wizard_summary(&view, &visual), one_selected);
    assert_eq!(wizard_note(&view, &visual), note);
    assert!(rendered(&mut visual, WIZARD_NOTE_SELECTOR).is_some());

    keys(&mut visual, "space");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(ADA_SLUG));
    assert_eq!(
        wizard_note(&view, &visual),
        note,
        "Space on the focused second card is refused too"
    );
    keys(&mut visual, "left space");
    assert_eq!(chosen_character(&view, &visual), None, "Space toggles off");
    assert_eq!(wizard_note(&view, &visual), None);

    click(&mut visual, bob);
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(BOB_SLUG));
}

#[gpui::test]
async fn advancing_needs_a_character_and_back_keeps_the_choices(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    assert_eq!(rendered(&mut visual, WIZARD_BACK_SELECTOR), None);

    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a character to continue")
    );
    assert_eq!(wizard_note(&view, &visual), None, "the footer says it once");
    assert_eq!(rendered(&mut visual, WIZARD_NOTE_SELECTOR), None);

    click(&mut visual, leak(new_chat_card_selector(BOB_SLUG)));
    keys(&mut visual, primary_enter());
    click(
        &mut visual,
        leak(new_chat_persona_selector(Some(DANA_SLUG))),
    );
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 3 of 3");

    click(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(DANA_SLUG.to_owned())
    );
    click(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(BOB_SLUG));

    keys(&mut visual, "tab");
    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "ada");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["Ada Lovelace, In 0 sessions"]
    );
    keys(&mut visual, primary_enter());
    assert_eq!(
        announced(&view, &visual),
        "Step 2 of 3",
        "the filter hides the chosen card without dropping the choice"
    );

    click(&mut visual, WIZARD_CLOSE_SELECTOR);
    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 1);
}

#[gpui::test]
async fn the_wizard_goes_back_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(BOB_SLUG)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 3 of 3");

    // From the preset select, the next stop is Back.
    keys(&mut visual, "tab");
    activate_focused(&mut visual);

    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    // From the persona filter: the grid, then Back.
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);

    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(BOB_SLUG));
    type_text(&mut visual, "ada");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["Ada Lovelace, In 0 sessions"],
        "the step starts on its filter again"
    );
}

#[gpui::test]
async fn the_next_step_key_in_the_open_preset_list_picks_the_preset_and_creates_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, warm) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    keys(&mut visual, "enter down");
    let option = leak(new_chat_preset_selector(warm));
    assert!(rendered(&mut visual, option).is_some(), "the list is open");
    assert_eq!(chosen_preset(&view, &visual), DEFAULT_SAMPLING_PRESET_ID);

    keys(&mut visual, primary_enter());

    assert_eq!(rendered(&mut visual, option), None);
    assert_eq!(chosen_preset(&view, &visual), warm);
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 1);

    keys(&mut visual, primary_enter());

    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 2);
}

#[gpui::test]
async fn settings_opened_over_the_wizard_forgets_the_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    submit(&mut visual, "/new");
    assert!(wizard_is_open(&view, &visual));

    // The toast about the remembered device stays clickable above the wizard.
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert_eq!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR), None);
    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    submit(&mut visual, "/new");
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
}

#[gpui::test]
async fn without_a_default_persona_the_wizard_preselects_none(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(BOB_SLUG)));
    keys(&mut visual, primary_enter());

    assert_eq!(
        persona_labels(&view, &visual),
        ["No persona", "Charles", "Dana"]
    );
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    keys(&mut visual, primary_enter());
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Creating a session with Bob Builder without a persona")
    );
    keys(&mut visual, primary_enter());

    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(stored_roles(&created), (Some(BOB_SLUG.to_owned()), None));
    assert_eq!(linked_preset(&created), DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(stored_messages(&created), Vec::new());
}

#[gpui::test]
async fn a_default_persona_that_is_not_stored_is_named_and_a_persona_must_be_chosen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some("ghost"));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());

    let error = wizard_error(&view, &visual).expect("the problem is shown");
    assert!(error.contains("ghost"), "{error}");
    assert!(error.contains("default_persona"), "{error}");
    assert!(rendered(&mut visual, WIZARD_ERROR_SELECTOR).is_some());
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Undecided);
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    type_text(&mut visual, "dan");
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::about).as_deref(),
        Some("A reader."),
        "without a pick the panel describes the first listed persona"
    );
    keys(&mut visual, "backspace backspace backspace");

    keys(&mut visual, "tab space");
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    assert_eq!(wizard_error(&view, &visual), None);
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 3 of 3");
}

#[gpui::test]
async fn the_wizard_refuses_an_unreadable_card_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    corrupt_stored_card(BOB_SLUG);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_wizard(&view, &mut visual);

    click(&mut visual, leak(new_chat_card_selector(BOB_SLUG)));

    assert_eq!(chosen_character(&view, &visual), None);
    let note = wizard_note(&view, &visual).expect("the reason is shown");
    assert!(note.starts_with("This card cannot be read:"), "{note}");
}

#[gpui::test]
async fn the_wizard_shows_the_stored_pictures_of_its_personas(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    let picture = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    adamantine_app::characters::set_persona_picture(&stored_database(), CHARLES_SLUG, picture)
        .expect("the persona picture is stored");

    open_wizard(&view, &mut visual);

    for (slug, expected) in [(CHARLES_SLUG, true), (DANA_SLUG, false)] {
        assert_eq!(
            wizard_value(&view, &visual, |wizard| wizard
                .persona_picture(slug)
                .is_some()),
            expected,
            "{slug}"
        );
    }
}

#[gpui::test]
async fn a_create_asked_for_again_before_the_chat_is_stored_adds_one_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    keys(
        &mut visual,
        &format!("{} {}", primary_enter(), primary_enter()),
    );

    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 2);
}

#[gpui::test]
async fn a_chat_that_cannot_be_created_keeps_the_wizard_open_with_the_reason(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, Some(CHARLES_SLUG));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card_selector(ADA_SLUG)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute("DELETE FROM personas WHERE slug = 'charles'", [])
        .expect("the persona is removed");

    keys(&mut visual, primary_enter());

    assert!(wizard_is_open(&view, &visual));
    let error = wizard_error(&view, &visual).expect("the refusal is shown");
    assert!(error.contains("persona not found: charles"), "{error}");
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), Some(first));
}

#[gpui::test]
async fn a_config_that_cannot_be_read_keeps_the_wizard_closed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    std::fs::write(
        adamantine_config::data_dir().join("config.toml"),
        "not = [valid",
    )
    .expect("the config is broken");

    submit(&mut visual, "/new");

    wait_until(&mut visual, |visual| sidebar_error(&view, visual).is_some());
    assert!(!wizard_is_open(&view, &visual));
}

const UNIMPORTABLE_PRESETS: [(&str, &str); 2] = [
    ("presets/instruct/Broken.json", "{ not json"),
    ("presets/template/Nameless.json", r#"{"story_string":""}"#),
];

/// Turns the data directory back into one whose preset import is still pending, with two preset
/// files that the import cannot take. An empty database file is one no migration has run on, and
/// the salt, so the keys, stay as they were.
fn leave_unimportable_presets_for_the_next_open() {
    let dir = adamantine_config::data_dir();
    std::fs::write(dir.join("data.db"), b"").expect("the database is emptied");
    for (file, contents) in UNIMPORTABLE_PRESETS {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().expect("a preset file is in a folder"))
            .expect("the preset folder is made");
        std::fs::write(path, contents).expect("the preset file is written");
    }
}

/// One sticky toast names both files and why each was left, and its Details repeats them.
fn assert_unimported_presets_are_named(
    visual: &mut VisualTestContext,
    feedback: &RefCell<Vec<FeedbackText>>,
) {
    let expected = [
        "Broken.json",
        "line 1",
        "Nameless.json",
        "missing field `name`",
    ];
    advance_feedback_clock(visual, Duration::from_secs(60));
    assert_eq!(toast_count(visual), 1);
    assert_toast_mentions(feedback, &expected);
    click(visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(feedback, "Preset files were not imported", &expected);
    for (file, _) in UNIMPORTABLE_PRESETS {
        assert!(adamantine_config::data_dir().join(file).is_file(), "{file}");
    }
}

#[gpui::test]
async fn unlocking_with_a_passkey_names_the_preset_files_that_were_not_imported(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    leave_unimportable_presets_for_the_next_open();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert_unimported_presets_are_named(&mut visual, &feedback);
}

#[gpui::test]
async fn a_remembered_device_unlock_names_the_preset_files_that_were_not_imported(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    close_app(window, view, visual, cx);
    leave_unimportable_presets_for_the_next_open();

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert_unimported_presets_are_named(&mut visual, &feedback);
}

#[gpui::test]
async fn plaintext_startup_shows_busy_until_the_database_opens(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    cx.executor().allow_parking();
    let (window, view) = cx.update(|cx| {
        init(cx).expect("GUI initialises");
        let window = open_main_window(
            cx,
            Config::default(),
            startup,
            dev_update_check(),
            ProcessInputs {
                environment: Environment::default(),
                askpass: None,
                credential_store: None,
                clock: system_clock(),
            },
        )
        .expect("main window opens");
        let view = window
            .read(cx)
            .expect("window is open")
            .view()
            .clone()
            .downcast::<AppView>()
            .expect("root hosts the app view");
        assert!(view.read(cx).is_busy(cx));
        assert!(view.read(cx).database().is_none());
        (window, view)
    });

    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
}

#[gpui::test]
async fn opening_a_plaintext_directory_names_the_preset_files_that_were_not_imported(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    leave_unimportable_presets_for_the_next_open();

    let (_view, mut visual) = open_visual_app_with(cx, startup);

    assert_unimported_presets_are_named(&mut visual, &feedback);
}

fn context_strip(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_value(view, visual, |chat, _| chat.context_strip())
}

fn send_hint(view: &Entity<AppView>, visual: &VisualTestContext) -> &'static str {
    chat_value(view, visual, |chat, _| chat.send_hint())
}

fn composer_placeholder(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_value(view, visual, |chat, cx| chat.composer_placeholder(cx))
}

fn writing_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.writing_status(cx))
}

fn drawn_writing_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| {
        chat.drawn_writing_status().map(str::to_owned)
    })
}

fn action_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).action_focused(window))
}

/// Tabs from the composer past the last chip, to whatever takes the focus after it.
fn tab_past_the_chips(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    focus_composer(visual);
    for _ in 0..3 {
        press(visual, "tab");
        if chip_focused(view, visual, ChipKind::Sampling) {
            press(visual, "tab");
            return;
        }
    }
    panic!("Tab did not reach the sampling chip");
}

/// A disabled button is not a Tab stop, so whether Tab can reach Send is whether it is enabled.
#[gpui::test]
async fn send_is_disabled_while_the_draft_is_empty_or_only_whitespace(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);

    tab_past_the_chips(&view, &mut visual);
    assert!(!action_focused(&view, &mut visual), "an empty draft");

    paste_into_composer(&mut visual, " \n \t ");
    tab_past_the_chips(&view, &mut visual);
    assert!(!action_focused(&view, &mut visual), "a blank draft");
    click(&mut visual, SEND_SELECTOR);
    assert_eq!(stored_messages(&id), Vec::new());
    focus_composer(&mut visual);
    for key in ["enter", primary_enter()] {
        press(&mut visual, key);
        assert!(
            !chat_value(&view, &visual, |chat, _| chat.is_generating()),
            "{key} sends no blank draft"
        );
        // A request the app refused would have ended by now and said why.
        assert_eq!(
            chat_value(&view, &visual, |chat, _| chat.error().map(str::to_owned)),
            None,
            "{key}"
        );
        assert_eq!(composer_text(&view, &visual).trim(), "", "{key}");
    }
    assert_eq!(stored_messages(&id), Vec::new());

    focus_composer(&mut visual);
    keys(&mut visual, "ctrl-a backspace");
    type_text(&mut visual, "hi");
    tab_past_the_chips(&view, &mut visual);
    assert!(action_focused(&view, &mut visual), "Send follows the chips");
    activate_focused(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
    assert_eq!(stored_messages(&id)[0], (Role::User, "hi".to_owned()));
    tab_past_the_chips(&view, &mut visual);
    assert!(
        !action_focused(&view, &mut visual),
        "sending empties the draft"
    );
}

const ENTER_SENDS_HINT: &str = "Enter to send \u{b7} Shift+Enter for a new line";
const MODIFIER_ENTER_SENDS_HINT: &str = if cfg!(target_os = "macos") {
    "Cmd+Enter to send \u{b7} Enter for a new line"
} else {
    "Ctrl+Enter to send \u{b7} Enter for a new line"
};

#[gpui::test]
async fn the_send_hint_follows_the_send_with_enter_setting(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    assert_eq!(send_hint(&view, &visual), ENTER_SENDS_HINT);
    let hint = rendered(&mut visual, SEND_HINT_SELECTOR).expect("the hint renders");
    let card = rendered(&mut visual, COMPOSER_CARD_SELECTOR).expect("the card renders");
    assert!(hint.top() >= card.bottom(), "{hint:?} {card:?}");

    open_settings(&mut visual);
    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    keys(&mut visual, "escape");

    assert_eq!(send_hint(&view, &visual), MODIFIER_ENTER_SENDS_HINT);
}

#[gpui::test]
async fn the_send_hint_reads_the_saved_setting_at_launch(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat_sending_with_shift_enter(cx, &server);

    assert_eq!(send_hint(&view, &visual), MODIFIER_ENTER_SENDS_HINT);
}

const COMPOSER_HINTS: &str = "   / commands  \u{b7}  @ mention";

#[gpui::test]
async fn the_composer_placeholder_names_the_sessions_character(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(composer_placeholder(&view, &visual), "Message\u{2026}");

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    assert_eq!(
        composer_placeholder(&view, &visual),
        format!("Message Ada Lovelace\u{2026}{COMPOSER_HINTS}")
    );

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(None),
    );
    assert_eq!(composer_placeholder(&view, &visual), "Message\u{2026}");
}

/// Opens the chat of a session whose character is Ada, sends a message and leaves the reply
/// streaming.
fn start_a_reply_from_ada(
    cx: &mut TestAppContext,
    stream: &ScriptedStream,
) -> (Entity<AppView>, VisualTestContext) {
    let (startup, _) = startup_with_roles(&[]);
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );
    type_message(&mut visual, "Say hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    (view, visual)
}

#[gpui::test]
async fn the_status_line_counts_the_seconds_a_reply_has_been_writing_and_escape_stops_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = start_a_reply_from_ada(cx, &stream);

    assert_eq!(
        writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 0s")
    );
    let status = rendered(&mut visual, WRITING_STATUS_SELECTOR).expect("the status line renders");
    let card = rendered(&mut visual, COMPOSER_CARD_SELECTOR).expect("the card renders");
    assert!(status.bottom() <= card.top(), "{status:?} {card:?}");

    visual.executor().advance_clock(Duration::from_secs(12));
    visual.run_until_parked();
    assert_eq!(
        drawn_writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 12s")
    );
    // The reply is silent, so only the timer asks for the redraw each second.
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    let redraws = Rc::new(Cell::new(0));
    let counted = redraws.clone();
    let _redraws_counted =
        visual.update(|_, cx| cx.observe(&chat, move |_, _| counted.set(counted.get() + 1)));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert_eq!(redraws.get(), 1);
    assert_eq!(
        drawn_writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 13s")
    );

    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(drawn_writing_status(&view, &visual), None);
    assert_eq!(rendered(&mut visual, WRITING_STATUS_SELECTOR), None);

    // Work the end of the reply started redraws a few more times. A timer that outlived the
    // reply would never leave three quiet seconds, and the wait would time out.
    wait_until(&mut visual, |visual| {
        redraws.set(0);
        for _ in 0..3 {
            visual.executor().advance_clock(Duration::from_secs(1));
            visual.run_until_parked();
        }
        redraws.get() == 0
    });
}

#[gpui::test]
async fn the_status_lines_stop_text_stops_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = start_a_reply_from_ada(cx, &stream);

    click(&mut visual, STATUS_STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    wait_until(&mut visual, |_| stream.client_left());
}

#[gpui::test]
async fn the_field_grows_with_its_text_to_eight_lines_and_then_scrolls(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    let mut height_with = |lines: usize| {
        paste_into_composer(&mut visual, &vec!["line"; lines].join("\n"));
        let height = rendered(&mut visual, COMPOSER_SELECTOR)
            .expect("the field renders")
            .size
            .height;
        visual.simulate_keystrokes("ctrl-a backspace");
        visual.run_until_parked();
        height
    };

    let (two, five, eight, twenty) = (
        height_with(2),
        height_with(5),
        height_with(8),
        height_with(20),
    );

    assert!(two < five && five < eight, "{two:?} {five:?} {eight:?}");
    assert_eq!(twenty, eight);
}

#[gpui::test]
async fn the_composer_is_one_card_holding_the_field_the_chips_and_send(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    let card = rendered(&mut visual, COMPOSER_CARD_SELECTOR).expect("the card renders");
    let field = rendered(&mut visual, COMPOSER_SELECTOR).expect("the field renders");
    let send = rendered(&mut visual, SEND_SELECTOR).expect("Send renders");
    for selector in [
        CHARACTER_CHIP_SELECTOR,
        PERSONA_CHIP_SELECTOR,
        SAMPLING_CHIP_SELECTOR,
        SEND_SELECTOR,
    ] {
        let control = rendered(&mut visual, selector).expect("the control renders");
        assert!(
            card.contains(&control.origin) && card.contains(&control.bottom_right()),
            "{selector} {control:?} {card:?}"
        );
        assert!(control.top() >= field.bottom(), "{selector} {control:?}");
        assert!(control.right() <= send.right(), "{selector} {control:?}");
    }
    let sampling = rendered(&mut visual, SAMPLING_CHIP_SELECTOR).expect("the chip renders");
    assert!(
        card.right() - send.right() < send.left() - card.left() && sampling.right() <= send.left(),
        "the chips sit on the right, before Send: {sampling:?} {send:?} {card:?}"
    );
}

/// The menus open upward from their chip with their right edges together. A window too narrow
/// for that shifts the menu to stay inside it, and a window too short makes the menu shorter
/// rather than let it cover its chip.
#[gpui::test]
async fn every_chip_menu_opens_inside_the_window_above_its_chip(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    for number in 0..12 {
        store_preset(&stored_database(), &format!("Preset {number:02}"), 0.5);
    }
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option_selector(Some("ada-lovelace")),
    );

    for window in [
        size(px(1200.), px(800.)),
        size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)),
    ] {
        visual.simulate_resize(window);
        visual.run_until_parked();
        for (chip, heading) in [
            (CHARACTER_CHIP_SELECTOR, "CHARACTER"),
            (PERSONA_CHIP_SELECTOR, "PERSONA"),
            (SAMPLING_CHIP_SELECTOR, "SAMPLING PRESET"),
        ] {
            let trigger = rendered(&mut visual, chip).expect("the chip renders");
            click(&mut visual, chip);
            let heading_bounds = rendered(&mut visual, heading).expect("the menu opens");
            assert!(
                heading_bounds.left() >= px(0.)
                    && heading_bounds.right() <= window.width
                    && heading_bounds.top() >= px(0.)
                    && heading_bounds.bottom() <= window.height,
                "{chip} in {window:?}: {heading_bounds:?}"
            );
            let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
            assert!(
                menu.top() >= px(0.) && menu.bottom() <= trigger.top(),
                "{chip} in {window:?} covers its chip: {menu:?} {trigger:?}"
            );
            // A shortened menu shortens its rows, not just its own box: what follows them,
            // the sampling menu's New preset row, stays inside it.
            let mut inside = vec![heading_bounds];
            if chip == SAMPLING_CHIP_SELECTOR {
                inside.push(bounds_of(&mut visual, SAMPLING_NEW_SELECTOR));
            }
            for part in inside {
                assert!(
                    part.top() >= menu.top() && part.bottom() <= menu.bottom(),
                    "{chip} in {window:?}: {part:?} leaves {menu:?}"
                );
            }
            if window.width == px(1200.) {
                // The heading ends one border and one padding inside the menu.
                // Layout snaps the popover to whole pixels and not the chip under it.
                let gap = trigger.right() - heading_bounds.right() - px(5.);
                assert!(gap.abs() < px(1.), "{chip}: {heading_bounds:?} {trigger:?}");
            }
            press(&mut visual, "escape");
        }
    }
}

/// The field is inset in the card's body, and the space around it is still part of the field to
/// whoever clicks it.
#[gpui::test]
async fn a_click_beside_the_field_inside_the_card_focuses_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    press(&mut visual, "escape");
    assert!(!composer_focused(&view, &mut visual));
    let body = rendered(&mut visual, COMPOSER_SELECTOR).expect("the body renders");

    visual.simulate_click(body.origin + point(px(3.), px(3.)), Modifiers::none());
    visual.run_until_parked();

    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn the_empty_composer_has_the_designs_measurements(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    let window = size(px(1200.), px(800.));
    visual.simulate_resize(window);
    visual.run_until_parked();
    let mut bounds =
        |selector: &'static str| rendered(&mut visual, selector).expect("the part renders");

    let chat = bounds(CHAT_SELECTOR);
    let card = bounds(COMPOSER_CARD_SELECTOR);
    let strip = bounds(CONTEXT_STRIP_SELECTOR);
    assert_eq!(card.left() - chat.left(), px(16.));
    assert_eq!(chat.right() - card.right(), px(16.));
    // A 52 px body over a 40 px footer, inside a 1 px border.
    assert_eq!(card.size.height, px(94.));
    assert_eq!(bounds(COMPOSER_SELECTOR).size.height, px(52.));
    assert_eq!(strip.top() - card.bottom(), px(6.));
    assert_eq!(window.height - strip.bottom(), px(12.));
    for chip in [
        CHARACTER_CHIP_SELECTOR,
        PERSONA_CHIP_SELECTOR,
        SAMPLING_CHIP_SELECTOR,
    ] {
        assert_eq!(bounds(chip).size.height, px(28.), "{chip}");
    }
    let send = bounds(SEND_SELECTOR);
    assert_eq!(send.size, size(px(32.), px(32.)));
    assert_eq!(card.right() - send.right(), px(9.));
    assert_eq!(card.bottom() - send.bottom(), px(9.));
}

const DROPPED_CARD: &str =
    r#"{"name": "Grace Hopper", "description": "An admiral.\nOf the navy.", "first_mes": "Hi."}"#;
const DROPPED_BOOK: &str = r#"{"name": "Lore", "entries": {"0": {"key": ["k"], "content": "c"}, "1": {"key": ["l"], "content": "d"}}}"#;

/// Writes `files` (name, contents) to a directory of their own and returns their paths in order.
fn files_to_import(files: &[(&str, &str)]) -> (TempDir, Vec<PathBuf>) {
    let dir = tempfile::tempdir().expect("a directory for the files");
    let paths = files
        .iter()
        .map(|(name, contents)| {
            let path = dir.path().join(name);
            std::fs::write(&path, contents).expect("the file is written");
            path
        })
        .collect();
    (dir, paths)
}

/// Drags `paths` from the platform into the window and holds them over `position`.
fn drag_files_over(
    visual: &mut VisualTestContext,
    position: gpui::Point<Pixels>,
    paths: &[PathBuf],
) {
    visual.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(paths.iter().cloned().collect()),
    });
    visual.simulate_event(FileDropEvent::Pending { position });
}

/// Drags `paths` over `position` and drops them there.
fn drop_files(visual: &mut VisualTestContext, position: gpui::Point<Pixels>, paths: &[PathBuf]) {
    drag_files_over(visual, position, paths);
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(visual);
}

fn import_view(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Entity<ImportView>> {
    view.read_with(visual, |view, cx| {
        view.library()?.read(cx).import_view().cloned()
    })
}

/// Waits for the Import view to read its files and returns its rows.
fn import_rows(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Vec<ImportRow> {
    wait_until(visual, |visual| {
        import_view(view, visual)
            .is_some_and(|import| import.read_with(visual, |import, _| !import.is_reading()))
    });
    import_view(view, visual)
        .expect("the Import view is open")
        .read_with(visual, |import, _| import.rows())
}

/// The rows as (kind, name, preview, state).
fn row_summaries(rows: &[ImportRow]) -> Vec<(Option<ImportKind>, &str, &str, &RowState)> {
    rows.iter()
        .map(|row| {
            (
                row.kind,
                row.name.as_str(),
                row.preview.as_str(),
                &row.state,
            )
        })
        .collect()
}

fn somewhere_in_the_window(visual: &mut VisualTestContext) -> gpui::Point<Pixels> {
    rendered(visual, SIDEBAR_SELECTOR)
        .expect("the sidebar is shown")
        .center()
}

#[gpui::test]
async fn files_dropped_on_the_window_show_the_overlay_then_one_row_per_item(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        ("lore.json", DROPPED_BOOK),
        ("Dana.txt", "A dancer.\nOf note."),
    ]);
    let position = somewhere_in_the_window(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR).is_some());
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));

    visual.simulate_event(FileDropEvent::Submit { position });
    let rows = import_rows(&view, &mut visual);

    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    assert!(rendered(&mut visual, IMPORT_VIEW_SELECTOR).is_some());
    assert_eq!(
        row_summaries(&rows),
        [
            (
                Some(ImportKind::CharacterCard),
                "Grace Hopper",
                "1 greeting",
                &RowState::Ready
            ),
            (
                Some(ImportKind::WorldBook),
                "Lore",
                "2 entries",
                &RowState::Ready
            ),
            (
                None,
                "Dana.txt",
                "",
                &RowState::Unreadable("Not a recognised file; choose its kind".to_owned())
            ),
        ]
    );
    let kinds: Vec<Vec<ImportKind>> = rows.iter().map(|row| row.kinds.clone()).collect();
    assert_eq!(
        kinds,
        [
            vec![ImportKind::CharacterCard, ImportKind::WorldBook],
            vec![ImportKind::CharacterCard, ImportKind::WorldBook],
            vec![ImportKind::Persona, ImportKind::SystemPrompt],
        ],
        "a row offers the kinds that read its extension"
    );
}

#[gpui::test]
async fn files_dropped_on_the_composer_are_not_imported(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let composer = rendered(&mut visual, COMPOSER_CARD_SELECTOR)
        .expect("the composer is shown")
        .center();

    drag_files_over(&mut visual, composer, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position: composer });
    settle_stored_work(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn files_dropped_while_settings_is_open_are_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    open_settings(&mut visual);
    let settings = rendered(&mut visual, SETTINGS_SELECTOR)
        .expect("Settings is shown")
        .center();

    drag_files_over(&mut visual, settings, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position: settings });
    settle_stored_work(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

#[gpui::test]
async fn files_dropped_while_a_data_operation_runs_are_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    let restore = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::Restore)
        })
        .expect("nothing else runs");

    drag_files_over(&mut visual, position, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    drop(restore);
}

fn in_the_library(visual: &mut VisualTestContext) -> gpui::Point<Pixels> {
    rendered(visual, LIBRARY_SELECTOR)
        .expect("the Library is shown")
        .center()
}

#[gpui::test]
async fn files_dropped_on_the_library_open_the_import_view_in_place_of_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = in_the_library(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR).is_some());
    visual.simulate_event(FileDropEvent::Submit { position });
    let rows = import_rows(&view, &mut visual);

    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    assert_eq!(
        row_summaries(&rows),
        [(
            Some(ImportKind::CharacterCard),
            "Grace Hopper",
            "1 greeting",
            &RowState::Ready
        )]
    );
    click(&mut visual, IMPORT_BACK_SELECTOR);
    assert!(import_view(&view, &visual).is_none());
    assert!(!library_closed(&view, &visual), "Back returns to the list");
    assert_eq!(
        card_labels(&view, &visual),
        ["Ada Lovelace, In 2 sessions", "Bob Builder, In 0 sessions"]
    );
}

#[gpui::test]
async fn a_drop_on_a_changed_draft_asks_first_and_cancel_drops_the_import(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");
    let position = in_the_library(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert_eq!(
        rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR),
        None,
        "a changed draft is asked about before anything is imported"
    );
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(&mut visual);
    assert!(guard_open(&mut visual));
    assert!(import_view(&view, &visual).is_none());
    drag_files_over(&mut visual, position, &paths);
    assert_eq!(
        rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR),
        None,
        "the guard takes no drop"
    );
    visual.simulate_event(FileDropEvent::Exited);
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);

    assert!(import_view(&view, &visual).is_none());
    assert_eq!(editor_name(&view, &visual), "Terse");

    drop_files(&mut visual, position, &paths);
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows.len(), 1);
    assert!(
        library(&view, &visual)
            .read_with(&visual, |library, _| library.sampling_editor().is_none())
    );
}

#[gpui::test]
async fn files_dropped_over_a_question_are_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    press(&mut visual, "delete");
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    let position = in_the_library(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(&mut visual);

    assert!(import_view(&view, &visual).is_none());
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_toasts_details_ask_about_a_changed_draft_before_they_show_the_import(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    submit(&mut visual, "/library");
    wait_until(&mut visual, |visual| {
        library(&view, visual).read_with(visual, |library, _| library.is_loaded())
    });
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");

    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);

    assert!(guard_open(&mut visual));
    assert!(import_view(&view, &visual).is_none());
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
}

/// Clicks Import… and answers the file dialog with `paths`.
fn import_through_the_dialog(visual: &mut VisualTestContext, paths: &[PathBuf]) {
    click(visual, LIBRARY_IMPORT_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    let paths = paths.to_vec();
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && options.multiple);
        Some(paths)
    });
    settle_stored_work(visual);
}

#[gpui::test]
async fn import_in_characters_reads_every_file_as_a_character_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("lore.json", DROPPED_BOOK)]);

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(
            Some(ImportKind::CharacterCard),
            "Lore",
            "0 greetings",
            &RowState::Ready
        )],
        "the World book signature is not looked at"
    );
}

#[gpui::test]
async fn import_in_personas_reads_a_text_file_as_a_persona(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[(" Dana .txt", "A dancer.\nOf note.")]);
    click(&mut visual, leak(rail_selector(Kind::Persona)));

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(
            Some(ImportKind::Persona),
            "Dana",
            "A dancer.",
            &RowState::Ready
        )]
    );
}

#[gpui::test]
async fn the_kind_select_reads_a_file_as_the_kind_chosen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("Dana.txt", "A dancer.\nOf note.")]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    assert_eq!(import_rows(&view, &mut visual)[0].kind, None);

    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, ImportKind::SystemPrompt),
    );
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(
            Some(ImportKind::SystemPrompt),
            "Dana",
            "A dancer.",
            &RowState::Ready
        )]
    );
    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, ImportKind::Persona),
    );
    assert_eq!(
        import_rows(&view, &mut visual)[0].kind,
        Some(ImportKind::Persona)
    );
}

const DROPPED_ADA: &str = r#"{"name": "Ada Lovelace", "description": "Another Ada."}"#;
const DROPPED_LOWERCASE_ADA: &str = r#"{"name": "ada lovelace", "description": "Yet another."}"#;

fn stored_character_names() -> Vec<String> {
    let mut names: Vec<String> = stored_database()
        .list_characters()
        .expect("the characters are listed")
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    names.sort();
    names
}

/// Clicks "Import N" and waits for the commit to end.
fn commit_import(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    click(visual, IMPORT_COMMIT_SELECTOR);
    wait_until(visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running().is_none())
    });
}

fn import_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    import_view(view, visual)
        .expect("the Import view is open")
        .read_with(visual, |import, _| import.status())
}

fn ready_count(view: &Entity<AppView>, visual: &VisualTestContext) -> usize {
    import_view(view, visual)
        .expect("the Import view is open")
        .read_with(visual, |import, _| import.ready_count())
}

#[gpui::test]
async fn rename_is_the_default_for_taken_names_and_skip_leaves_an_item_out(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("ada.json", DROPPED_ADA),
        ("ada-again.json", DROPPED_LOWERCASE_ADA),
        ("grace.json", DROPPED_CARD),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    let shown: Vec<(&str, Option<CollisionChoice>)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.collision))
        .collect();
    assert_eq!(
        shown,
        [
            ("Ada Lovelace (2)", Some(CollisionChoice::Rename)),
            ("ada lovelace (3)", Some(CollisionChoice::Rename)),
            ("Grace Hopper", None),
        ]
    );
    assert_eq!(ready_count(&view, &visual), 3);

    pick(
        &mut visual,
        leak(collision_select_selector(1, 0)),
        collision_option_selector(1, 0, CollisionChoice::Skip),
    );
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[1].name.as_str(), rows[1].collision, &rows[1].state),
        (
            "ada lovelace",
            Some(CollisionChoice::Skip),
            &RowState::Skipped
        )
    );
    assert_eq!(ready_count(&view, &visual), 2);

    commit_import(&view, &mut visual);

    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(
        states,
        [RowState::Imported, RowState::Skipped, RowState::Imported]
    );
    assert_eq!(
        stored_character_names(),
        [
            "Ada Lovelace",
            "Ada Lovelace (2)",
            "Bob Builder",
            "Grace Hopper"
        ]
    );
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 2")
    );
    assert!(
        !feedback
            .borrow()
            .iter()
            .any(|text| matches!(text, FeedbackText::Toast(text) if text.starts_with("Imported"))),
        "no toast while the Library shows the result"
    );
}

/// Stores Grace Hopper from another connection after the Import view has read the stored
/// names, so the row that brings her fails when it is stored.
fn store_grace_behind_the_import_view() {
    import_card(&stored_database(), DROPPED_CARD);
}

#[gpui::test]
async fn a_row_that_fails_to_store_shows_why_and_the_others_are_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        (
            "dashed.json",
            r#"{"name": "Ada-Lovelace", "description": "d"}"#,
        ),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[1].name.as_str(), rows[1].collision),
        ("Ada-Lovelace (2)", Some(CollisionChoice::Rename)),
        "a name sharing the stored Ada's key is taken"
    );
    store_grace_behind_the_import_view();

    commit_import(&view, &mut visual);

    let rows = import_rows(&view, &mut visual);
    let RowState::Failed(reason) = &rows[0].state else {
        panic!("the first row fails: {:?}", rows[0]);
    };
    assert!(reason.contains("Grace Hopper"), "{reason}");
    assert_eq!(rows[1].state, RowState::Imported);
    assert_eq!(
        stored_character_names(),
        [
            "Ada Lovelace",
            "Ada-Lovelace (2)",
            "Bob Builder",
            "Grace Hopper"
        ]
    );
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 2")
    );
}

#[gpui::test]
async fn a_commit_that_ends_after_the_library_closed_is_a_toast_that_reopens_the_result(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        (
            "dashed.json",
            r#"{"name": "Ada-Lovelace", "description": "d"}"#,
        ),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    assert_eq!(ready_count(&view, &visual), 2);
    store_grace_behind_the_import_view();
    // Another connection holds the write lock, so the commit waits on its first row.
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");

    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::ImportCommit)
    );
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_text(&feedback, "Imported 1 of 2");
    assert_eq!(
        stored_character_names(),
        [
            "Ada Lovelace",
            "Ada-Lovelace (2)",
            "Bob Builder",
            "Grace Hopper"
        ]
    );
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert!(
        matches!(states.as_slice(), [RowState::Failed(_), RowState::Imported]),
        "{states:?}"
    );
    assert!(rendered(&mut visual, IMPORT_VIEW_SELECTOR).is_some());
}

#[gpui::test]
async fn a_toasts_details_leave_an_import_that_is_still_committing_in_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    let (_others, others) =
        files_to_import(&[("dana.json", r#"{"name": "Dana", "description": "d"}"#)]);
    drop_files(&mut visual, position, &others);
    import_rows(&view, &mut visual);
    let committing = import_view(&view, &visual).expect("the second Import view is open");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken again");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::ImportCommit)
    );

    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);

    assert_eq!(import_view(&view, &visual), Some(committing.clone()));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running().is_none())
    });
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_replace_aborted_after_the_library_closed_is_a_toast_that_says_why(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;

    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("ada.json", DROPPED_ADA)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    // A backups directory that cannot be written makes the backup fail once it has read the
    // database, which waits on the write lock another connection holds until the Library is
    // closed.
    let backups = adamantine_config::data_dir().join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory is made");
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o555))
        .expect("the backups directory is read-only");
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");

    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::ImportCommit)
    );
    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_mentions(
        &feedback,
        &["The backup taken before replacing failed, so nothing was imported: "],
    );
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    let status = import_status(&view, &visual).expect("the abort is reported");
    assert!(
        status.starts_with("The backup taken before replacing failed, so nothing was imported: "),
        "{status}"
    );
}

#[gpui::test]
async fn an_import_is_chosen_and_committed_by_keyboard_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) =
        files_to_import(&[("ada.json", DROPPED_ADA), ("grace.json", DROPPED_CARD)]);

    // From the filter: Import….
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    visual.simulate_path_prompt_response(|_| Some(paths.clone()));
    settle_stored_work(&mut visual);
    assert_eq!(import_rows(&view, &mut visual)[0].name, "Ada Lovelace (2)");

    // The first file's kind, then its collision choice.
    keys(&mut visual, "tab tab");
    keys(&mut visual, "enter down enter");
    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows[0].collision, Some(CollisionChoice::Skip));
    // The second file's kind, then "Import 1".
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running().is_none())
            && import_status(&view, visual).as_deref() == Some("Imported 1 of 1")
    });

    assert_eq!(
        stored_character_names(),
        ["Ada Lovelace", "Bob Builder", "Grace Hopper"]
    );
}

/// The library start-up with a third chat of Ada's, so Replace has "Used by 3 sessions" to name.
fn library_startup_with_ada_in_three_chats() -> Startup {
    let (startup, _) = library_startup();
    let mut db = stored_database();
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: ADA_SLUG,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
        &adamantine_core::preset::ContextPreset::default(),
    )
    .expect("a session is created");
    startup
}

const REPLACE_ADA_QUESTION: &str = "Replace the character card \"Ada Lovelace\" with the imported \
     one? Used by 3 sessions. Every field is overwritten, and a backup is taken before the import.";

/// Chooses Replace for the `item`th item of the `file`th file, which opens its confirmation.
fn choose_replace(visual: &mut VisualTestContext, file: usize, item: usize) {
    pick(
        visual,
        leak(collision_select_selector(file, item)),
        collision_option_selector(file, item, CollisionChoice::Replace),
    );
    settle_stored_work(visual);
}

/// Whether the open collision select of the `item`th item of the `file`th file offers Replace.
fn offers_replace(visual: &mut VisualTestContext, file: usize, item: usize) -> bool {
    click(visual, leak(collision_select_selector(file, item)));
    let offered = rendered(
        visual,
        leak(collision_option_selector(
            file,
            item,
            CollisionChoice::Replace,
        )),
    )
    .is_some();
    press(visual, "escape");
    offered
}

fn backup_point_count() -> usize {
    adamantine_app::backup_points::list_backup_points(&adamantine_config::data_dir(), None)
        .expect("the backup points are listed")
        .len()
}

#[gpui::test]
async fn replace_is_offered_against_a_stored_item_and_asks_naming_the_sessions_that_use_it(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = library_startup_with_ada_in_three_chats();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let grace_again = DROPPED_CARD.replace("Grace Hopper", "grace hopper");
    let (_files, paths) = files_to_import(&[
        ("ada.json", DROPPED_ADA),
        ("ada-again.json", DROPPED_LOWERCASE_ADA),
        ("grace.json", DROPPED_CARD),
        ("grace-again.json", &grace_again),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    assert!(
        offers_replace(&mut visual, 0, 0),
        "a stored item has the name"
    );
    assert!(
        !offers_replace(&mut visual, 3, 0),
        "only an earlier row has the name, so nothing stored would be replaced"
    );

    choose_replace(&mut visual, 0, 0);

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Replace item",
            body: REPLACE_ADA_QUESTION.into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[0].name.as_str(), rows[0].collision),
        ("Ada Lovelace (2)", Some(CollisionChoice::Rename)),
        "Cancel has the focus and keeps Rename"
    );

    choose_replace(&mut visual, 1, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        import_rows(&view, &mut visual)[1].collision,
        Some(CollisionChoice::Replace)
    );
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let rows = import_rows(&view, &mut visual);
    let shown_rows: Vec<(&str, Option<CollisionChoice>, &RowState)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.collision, &row.state))
        .collect();
    assert_eq!(
        shown_rows[..2],
        [
            (
                "Ada Lovelace",
                Some(CollisionChoice::Replace),
                &RowState::Ready
            ),
            (
                "ada lovelace (2)",
                Some(CollisionChoice::Rename),
                &RowState::Ready
            ),
        ]
    );
    assert!(
        !offers_replace(&mut visual, 1, 0),
        "the first row replaces Ada, so the second cannot"
    );
    assert_eq!(ready_count(&view, &visual), 4);

    pick(
        &mut visual,
        leak(collision_select_selector(0, 0)),
        collision_option_selector(0, 0, CollisionChoice::Rename),
    );
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[1].name.as_str(), rows[1].collision),
        ("ada lovelace (3)", Some(CollisionChoice::Rename)),
        "a Replace that stopped applying never comes back unconfirmed"
    );
}

#[gpui::test]
async fn a_confirmed_replace_backs_up_then_overwrites_the_stored_item_in_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ada_session) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("ada.json", DROPPED_ADA)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    let points_before = backup_point_count();

    commit_import(&view, &mut visual);

    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows[0].state, RowState::Imported);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
    assert_eq!(backup_point_count(), points_before + 1);
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    let ada = stored_database()
        .load_character(ADA_SLUG)
        .expect("Ada keeps her key");
    assert_eq!(ada.description, "Another Ada.");
    assert_eq!(stored_roles(&ada_session).0.as_deref(), Some(ADA_SLUG));
}

/// A plaintext start-up whose one session is Ada's with the persona Charles.
fn startup_with_ada_and_charles() -> Startup {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: ADA_SLUG,
            persona: Some(CHARLES_SLUG),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
        &adamantine_core::preset::ContextPreset::default(),
    )
    .expect("a session is created");
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

#[gpui::test]
async fn replacing_the_open_chats_persona_recounts_its_prompt(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 10);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting_configured(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        startup_with_ada_and_charles(),
    );
    allow_library_reads(&visual);
    wait_for_strip_reading(&view, &mut visual, "10 / 8,192 tokens");
    type_message(&mut visual, "Hello.");
    wait_for_strip_reading(&view, &mut visual, "10 / 8,192 tokens");
    let (_files, paths) = files_to_import(&[("Charles.txt", "A zebra and a zebra.")]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, ImportKind::Persona),
    );
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    commit_import(&view, &mut visual);

    wait_for_strip_reading(&view, &mut visual, "12 / 8,192 tokens");
}

#[gpui::test]
async fn a_failed_backup_before_a_replace_stores_nothing_says_why_and_can_be_retried(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) =
        files_to_import(&[("ada.json", DROPPED_ADA), ("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    // A file where the backups directory belongs makes the backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("the file is written");

    commit_import(&view, &mut visual);

    let status = import_status(&view, &visual).expect("the abort is reported");
    assert!(
        status.starts_with("The backup taken before replacing failed, so nothing was imported: "),
        "{status}"
    );
    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(states, [RowState::Ready, RowState::Ready]);
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    assert_eq!(
        stored_database()
            .load_character(ADA_SLUG)
            .expect("Ada is stored")
            .description,
        "The model-facing definition."
    );

    std::fs::remove_file(adamantine_config::data_dir().join("backups"))
        .expect("the file is removed");
    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 2"),
        "the same rows are tried again"
    );
    assert_eq!(
        stored_character_names(),
        ["Ada Lovelace", "Bob Builder", "Grace Hopper"]
    );
    assert_eq!(
        stored_database()
            .load_character(ADA_SLUG)
            .expect("Ada is stored")
            .description,
        "Another Ada."
    );
}

// Restore of a backup point from Settings › Data & security.

const RESTORE_QUESTION: &str = "Restore backup point";
const DISCARD_QUESTION: &str = "Discard newer data";
const RESTORED_TOAST: &str =
    "The backup point is restored. The replaced data is kept as a safety copy.";

/// The form of the restore confirmation, while it is open.
fn restore_form(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<RestoreDialog> {
    view.read_with(visual, |view, _| {
        view.restore_dialog()
            .cloned()
            .expect("the restore confirmation is open")
    })
}

fn restore_dialog_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.restore_dialog().is_some())
}

fn input_blocked(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.input_blocked())
}

/// Waits until a restore has run and the window takes input again.
fn wait_for_restore(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        !input_blocked(view, visual)
            && view
                .read_with(visual, |view, _| view.data_operations().running())
                .is_none()
    });
    settle_stored_work(visual);
}

fn settings_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual)
        .read_with(visual, |settings, _| settings.error().map(str::to_owned))
}

/// The last question asked in a modal, as its title and body.
fn last_question(shown: &RefCell<Vec<FeedbackText>>) -> (&'static str, String) {
    shown
        .borrow()
        .iter()
        .rev()
        .find_map(|text| match text {
            FeedbackText::Question { title, body } => Some((*title, body.to_string())),
            _ => None,
        })
        .expect("a question was asked")
}

fn questions_asked(shown: &RefCell<Vec<FeedbackText>>, title: &str) -> usize {
    shown
        .borrow()
        .iter()
        .filter(
            |text| matches!(text, FeedbackText::Question { title: asked, .. } if *asked == title),
        )
        .count()
}

fn sidebar_session_ids(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .sessions()
            .iter()
            .map(|session| session.id.clone())
            .collect()
    })
}

fn safety_copies() -> usize {
    match std::fs::read_dir(adamantine_config::data_dir().join("pre_restore")) {
        Ok(entries) => entries.count(),
        Err(_) => 0,
    }
}

/// Stores a new session named `name` in the plaintext database of the data directory.
fn store_session(name: &str) -> String {
    let mut db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &adamantine_core::session::Session::default())
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, name).expect("session is renamed");
    id
}

/// A plaintext directory with one session, "kept", in its only backup point and a second,
/// "later", stored after it. Returns the start-up, the point and both session ids.
fn directory_with_a_session_after_its_backup() -> (Startup, String, String, String) {
    let (startup, ids) = seeded_startup(&[("kept", 1)]);
    take_points(1);
    let later = store_session("later");
    let point = indexed_points_newest_first().remove(0);
    (startup, point, ids[0].clone(), later)
}

/// Room left under a row scrolled into view, clear of Settings' bottom padding.
const SETTINGS_BOTTOM_MARGIN: f32 = 24.;

/// Waits until the open Settings lists `count` backup points, then scrolls Settings until the
/// last of them is in view, so a click reaches every row.
fn show_listed_points(view: &Entity<AppView>, visual: &mut VisualTestContext, count: usize) {
    wait_until(visual, |visual| {
        listed_point_count(view, visual) == Some(count)
    });
    let last = settings_modal(view, visual).read_with(visual, |settings, _| {
        let points = settings
            .backup_points()
            .cloned()
            .expect("read")
            .expect("listed");
        points.last().expect("a point is listed").id.clone()
    });
    let row = leak(backup_point_selector(&last));
    for _ in 0..5 {
        let shown = rendered(visual, SETTINGS_SELECTOR).expect("Settings is open");
        let bounds = rendered(visual, row).expect("the row is drawn");
        let overflow = bounds.bottom() - (shown.bottom() - px(SETTINGS_BOTTOM_MARGIN));
        if overflow <= px(0.) {
            return;
        }
        let over = rendered(visual, leak(settings_row_selector(Row::Verify)))
            .unwrap_or(shown)
            .center();
        visual.simulate_event(ScrollEvent {
            position: over,
            delta: ScrollDelta::Pixels(point(px(0.), -overflow)),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    }
    panic!("Settings never scrolled the backup points into view");
}

/// Presses Tab until the backup point list of the open Settings has the focus.
fn tab_to_backup_points(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let settings = settings_modal(view, visual);
    for _ in 0..40 {
        let focused =
            visual.update(|window, cx| settings.read(cx).backup_points_focus().is_focused(window));
        if focused {
            return;
        }
        keys(visual, "tab");
    }
    panic!("Tab never reached the backup point list");
}

#[gpui::test]
async fn up_and_down_pick_a_backup_point_whose_menu_outlasts_a_new_read_of_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(3);
    let points = indexed_points_newest_first();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 3);
    tab_to_backup_points(&view, &mut visual);

    keys(&mut visual, "down down down up");
    keys(&mut visual, "shift-f10");
    // A backup ends, and the list is read again with the new point on top.
    start_back_up_now(&view, &mut visual);
    show_listed_points(&view, &mut visual, 4);
    choose_from_menu(&mut visual, 1);

    assert_eq!(
        restore_form(&view, &visual).read_with(&visual, |form, _| form.point_id().to_owned()),
        points[1]
    );
}

#[gpui::test]
async fn a_restore_by_keyboard_brings_the_point_back_and_keeps_the_open_session_and_the_draft(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, point, kept, later) = directory_with_a_session_after_its_backup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &kept);
    type_message(&mut visual, "an unsent thought");
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(1)
    });

    tab_to_backup_points(&view, &mut visual);
    keys(&mut visual, "down");
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);

    let (title, body) = last_question(&shown);
    assert_eq!(title, RESTORE_QUESTION);
    let listed = settings_modal(&view, &visual).read_with(&visual, |settings, _| {
        settings
            .backup_points()
            .cloned()
            .expect("read")
            .expect("listed")[0]
            .clone()
    });
    for named in [
        listed.when_label(),
        listed.kind_label().to_owned(),
        listed.size_label(),
        listed.key_status_label(),
        "replaced".to_owned(),
        "safety copy until the next restore".to_owned(),
    ] {
        assert!(body.contains(&named), "{named:?} is not named in {body:?}");
    }
    assert!(!restore_form(&view, &visual).read_with(&visual, |form, _| form.needs_passkey()));
    activate_focused(&mut visual);
    assert!(!restore_dialog_open(&view, &visual), "Cancel has the focus");
    assert_eq!(stored_sessions().len(), 2, "nothing is restored on Cancel");

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    wait_for_restore(&view, &mut visual);

    let stored: Vec<String> = stored_sessions().into_iter().map(|s| s.id).collect();
    assert_eq!(stored, std::slice::from_ref(&kept));
    assert!(!stored.contains(&later));
    assert_eq!(
        sidebar_session_ids(&view, &visual),
        std::slice::from_ref(&kept)
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.open_session_id().map(str::to_owned)),
        Some(kept)
    );
    assert_eq!(composer_text(&view, &visual), "an unsent thought");
    assert_eq!(safety_copies(), 1);
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(questions_asked(&shown, DISCARD_QUESTION), 0);
    assert_toast_text(&shown, RESTORED_TOAST);
    assert_eq!(indexed_points_newest_first(), [point]);
}

#[gpui::test]
async fn after_a_restore_that_removes_the_open_session_no_session_is_shown(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, point, kept, later) = directory_with_a_session_after_its_backup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &later);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(sidebar_session_ids(&view, &visual), [kept]);
    assert_eq!(
        view.read_with(&visual, |view, _| view.open_session_id().map(str::to_owned)),
        None
    );
}

#[cfg(unix)]
#[gpui::test]
async fn the_window_takes_no_input_while_a_restore_runs_and_a_close_waits_for_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("only", 1)]);
    take_points(2);
    let diff = indexed_points_newest_first().remove(0);
    // The diff: the restore reads it, the closing backup reads only the base.
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "typed before");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);

    click(&mut visual, leak(restore_selector(&diff)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| input_blocked(&view, visual));

    assert!(rendered(&mut visual, LOAN_PROGRESS_SELECTOR).is_some());
    assert!(
        view.read_with(&visual, |view, _| view.database().is_none()),
        "no connection is open while the database is replaced"
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::Restore)
    );
    let collapsed = view.read_with(&visual, |view, _| view.sidebar_collapsed());
    for selector in [SEARCH_SELECTOR, leak(row_selector(&ids[0]))] {
        let control = bounds_of(&mut visual, selector);
        visual.simulate_click(control.center(), Modifiers::none());
        visual.run_until_parked();
        type_text(&mut visual, "typed during");
    }
    keys(&mut visual, TOGGLE_SIDEBAR_KEYS);
    keys(&mut visual, "escape");
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "",
        "a click on Settings beneath does not reach it"
    );
    assert_eq!(composer_text(&view, &visual), "typed before");
    assert_eq!(
        view.read_with(&visual, |view, _| view.sidebar_collapsed()),
        collapsed
    );
    assert!(
        input_blocked(&view, &visual),
        "Escape does not end the block"
    );
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));

    assert!(!visual.simulate_close(), "the window waits for the restore");
    visual.run_until_parked();
    assert!(input_blocked(&view, &visual));
    held.release();

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(safety_copies(), 1, "the restore ran");
    assert_eq!(
        indexed_points_newest_first().len(),
        3,
        "the closing backup is taken after the restore"
    );
}

/// An encrypted directory unlocked with [`PASSKEY`] whose backup index holds, ahead of a point
/// under [`PASSKEY`], the base of a chain made under [`ARCHIVED_PASSKEY`] from a database with
/// one session, "From the old passkey". Returns the archived base's id.
fn open_with_an_archived_session_chain(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, String) {
    let (startup, archived) = archived_session_chain();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    (view, visual, archived)
}

/// The directory [`open_with_an_archived_session_chain`] opens, still locked, and the archived
/// base's id.
fn archived_session_chain() -> (Startup, String) {
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a current point");

    let earlier = tempfile::tempdir().expect("temp dir");
    let salt = read_salt(&dir).expect("the salt reads");
    let archived = adamantine_core::crypto::derive_key_set(passkey(ARCHIVED_PASSKEY), &salt)
        .expect("the archived keys derive");
    let mut old = Database::open(&earlier.path().join("data.db"), Some(archived.db_key()))
        .expect("the old database is created");
    let id = adamantine_core::session::generate_session_id();
    old.insert_session(&id, &adamantine_core::session::Session::default())
        .expect("session is stored");
    sessions_store::rename_session(&old, &id, "From the old passkey").expect("renamed");
    drop(old);
    back_up_now(earlier.path(), Some(&archived), &BackupConfig::default()).expect("a base");

    let backups = dir.join("backups");
    let earlier_index =
        adamantine_backup::index::load_index(&earlier.path().join("backups/index.json"))
            .expect("index reads");
    for entry in &earlier_index.entries {
        std::fs::copy(
            earlier.path().join("backups").join(&entry.filename),
            backups.join(&entry.filename),
        )
        .expect("the file is copied");
    }
    let mut index =
        adamantine_backup::index::load_index(&backups.join("index.json")).expect("index reads");
    index
        .entries
        .splice(0..0, earlier_index.entries.iter().cloned());
    adamantine_backup::index::save_index(&backups.join("index.json"), &index).expect("index saved");

    let startup = launch::acquire(&Target::explicit(&dir));
    (startup, earlier_index.entries[0].id.clone())
}

fn open_session_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    view.read_with(visual, |view, _| {
        let db = view.database().expect("the database is open");
        sessions_store::list_sessions(db, &DisplaySettings::new(&[], None))
            .expect("sessions list")
            .into_iter()
            .map(|session| session.name)
            .collect()
    })
}

fn submit_restore_form(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let form = restore_form(view, visual);
    click(visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(visual, |visual| {
        !restore_dialog_open(view, visual) || !form.read_with(visual, |form, _| form.is_busy())
    });
}

#[gpui::test]
async fn restoring_an_archived_point_asks_for_its_passkey_and_keeps_the_current_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, archived) = open_with_an_archived_session_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(2)
    });

    // The row's context menu offers Restore… first.
    let row =
        rendered(&mut visual, leak(backup_point_selector(&archived))).expect("the row is drawn");
    right_click_at(&mut visual, row.center());
    choose_from_menu(&mut visual, 1);
    let form = restore_form(&view, &visual);
    assert!(form.read_with(&visual, |form, cx| form.needs_passkey()
        && form.is_masked(cx)));
    assert!(last_question(&shown).1.contains("Archived (key "));

    submit_restore_form(&view, &mut visual);
    assert_eq!(
        form.read_with(&visual, |form, _| form.error().map(str::to_owned)),
        Some("Enter the passkey this chain was made with.".to_owned())
    );

    click(&mut visual, RESTORE_PASSKEY_SELECTOR);
    type_into_focus(&mut visual, "not the passkey");
    submit_restore_form(&view, &mut visual);
    assert_eq!(
        form.read_with(&visual, |form, _| form.error().map(str::to_owned)),
        Some("That passkey does not open this chain.".to_owned())
    );
    assert_eq!(
        safety_copies(),
        0,
        "nothing is restored with a wrong passkey"
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );

    click(&mut visual, RESTORE_PASSKEY_SELECTOR);
    keys(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    submit_restore_form(&view, &mut visual);
    wait_for_restore(&view, &mut visual);

    assert!(!restore_dialog_open(&view, &visual));
    assert_eq!(open_session_names(&view, &visual), ["From the old passkey"]);
    assert_eq!(safety_copies(), 1);
    let dir = adamantine_config::data_dir();
    let current = adamantine_core::crypto::derive_key_set(
        passkey(PASSKEY),
        &read_salt(&dir).expect("the salt reads"),
    )
    .expect("the keys derive");
    assert!(
        Database::open(&dir.join("data.db"), Some(current.db_key())).is_ok(),
        "the restored database is written under the current passkey"
    );
    let config = std::fs::read_to_string(adamantine_config::config_path()).unwrap_or_default();
    assert!(!config.contains(ARCHIVED_PASSKEY), "{config}");
    assert!(!saved_config().unlock.remember_device);
}

/// Rewinds the plaintext database of the data directory to schema 15, from before the
/// instruct, context and reasoning presets moved into it.
fn rewind_to_before_the_preset_import() {
    let connection = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens");
    connection
        .execute_batch(
            "DELETE FROM schema_version WHERE version > 15;
             DROP TRIGGER keep_default_sampling_preset;
             DROP TABLE instruct_presets;
             DROP TABLE context_presets;
             DROP TABLE reasoning_presets;",
        )
        .expect("rewound");
}

fn context_presets_named(name: &str) -> i64 {
    let connection = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens");
    connection
        .query_row(
            "SELECT COUNT(*) FROM context_presets WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .expect("counted")
}

fn schema_version() -> i64 {
    let connection = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens");
    connection
        .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
            row.get(0)
        })
        .expect("read")
}

#[gpui::test]
async fn a_restore_that_would_discard_newer_data_asks_again_and_upgrades_the_old_backup(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    let current = schema_version();
    rewind_to_before_the_preset_import();
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    drop(
        Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database is upgraded again"),
    );
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens")
        .execute(
            "INSERT INTO context_presets (id, name, story_string, example_separator, chat_start)
             VALUES (?1, 'Mine', 'story', '***', 'start')",
            [Uuid::new_v4().to_string()],
        )
        .expect("a context preset of the user's is stored");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    let (title, body) = last_question(&shown);
    assert_eq!(title, DISCARD_QUESTION);
    assert!(body.contains("context presets: 1"), "{body}");
    for uncounted in ["instruct presets", "reasoning presets", "sampling presets"] {
        assert!(!body.contains(uncounted), "{body}");
    }
    assert_eq!(
        context_presets_named("Mine"),
        1,
        "nothing changes before the answer"
    );
    assert_eq!(safety_copies(), 0);
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert!(!input_blocked(&view, &visual));
    activate_focused(&mut visual);
    assert_eq!(
        rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
        None,
        "Cancel has the focus"
    );
    assert_eq!(context_presets_named("Mine"), 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(
        context_presets_named("Mine"),
        0,
        "the newer preset is discarded"
    );
    assert_eq!(
        schema_version(),
        current,
        "the old backup is upgraded as it reopens"
    );
    assert_eq!(safety_copies(), 1);
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_toast_text(&shown, RESTORED_TOAST);
}

#[gpui::test]
async fn restore_is_refused_inline_while_another_data_operation_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");

    let row = rendered(&mut visual, leak(backup_point_selector(&point))).expect("the row is drawn");
    right_click_at(&mut visual, row.center());
    choose_from_menu(&mut visual, 1);

    assert!(!restore_dialog_open(&view, &visual));
    assert_eq!(
        settings_error(&view, &visual).as_deref(),
        Some("Wait for the index rebuild to finish before starting another data operation.")
    );
    assert_eq!(safety_copies(), 0);
    drop(rebuilding);
}

#[gpui::test]
async fn restore_is_refused_inline_while_a_reply_streams(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    type_message(&mut visual, "Tell me a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));

    assert!(!restore_dialog_open(&view, &visual));
    assert_eq!(
        settings_error(&view, &visual).as_deref(),
        Some("Wait for the reply to finish before restoring a backup point.")
    );
    assert!(is_generating(&view, &visual));
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(safety_copies(), 0);
}

#[cfg(unix)]
#[gpui::test]
async fn every_close_during_a_restore_waits_for_it_then_the_closing_backup_closes_the_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("only", 1)]);
    take_points(2);
    let diff = indexed_points_newest_first().remove(0);
    // The diff: the restore reads it, the closing backup reads only the base.
    let mut held = HeldFile::new(point_file(1));
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);
    click(&mut visual, leak(restore_selector(&diff)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| input_blocked(&view, visual));

    let first = visual.simulate_close();
    visual.run_until_parked();
    let second = visual.simulate_close();
    visual.run_until_parked();
    let signalled = cx.update(|cx| answer_quit_signal(window, cx));
    visual.run_until_parked();
    let open_mid_restore = cx.update(|cx| cx.windows().len()) == 1;
    let blocked_mid_restore = open_mid_restore && input_blocked(&view, &visual);
    // Released, and read by the restore, before asserting, so a failure here does not leave the
    // restore blocked on the held file.
    held.release();
    wait_until(&mut visual, |_| safety_copies() == 1);

    assert!(
        !first && !second,
        "no close request closes the window mid-restore"
    );
    assert_eq!(signalled, ControlFlow::Continue(()));
    assert!(
        open_mid_restore,
        "the window is open while the restore runs"
    );
    assert!(blocked_mid_restore, "the restore is still running");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        indexed_points_newest_first().len(),
        3,
        "the closing backup is taken after the restore"
    );
}

#[gpui::test]
async fn a_restore_over_data_that_cannot_be_counted_asks_and_then_goes_through(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    let current = schema_version();
    rewind_to_before_the_preset_import();
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    drop(
        Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database is upgraded again"),
    );
    let (view, mut visual) = open_visual_app_with(cx, startup);
    // A table the schema version promises is gone, so its rows cannot be counted.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens")
        .execute_batch("DROP TABLE reasoning_presets")
        .expect("the table is dropped");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    let (title, body) = last_question(&shown);
    assert_eq!(title, DISCARD_QUESTION);
    assert!(body.contains("could not be read to count them"), "{body}");
    assert_eq!(safety_copies(), 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(safety_copies(), 1);
    assert_eq!(schema_version(), current);
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_toast_text(&shown, RESTORED_TOAST);
}

#[gpui::test]
async fn a_restore_confirmed_after_another_operation_began_is_refused_both_times(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    rewind_to_before_the_preset_import();
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    drop(
        Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database is upgraded again"),
    );
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens")
        .execute(
            "INSERT INTO context_presets (id, name, story_string, example_separator, chat_start)
             VALUES (?1, 'Mine', 'story', '***', 'start')",
            [Uuid::new_v4().to_string()],
        )
        .expect("a context preset of the user's is stored");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    let begin_rebuild = |visual: &VisualTestContext| {
        view.read_with(visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs")
    };
    let refused = "Wait for the index rebuild to finish before starting another data operation.";

    click(&mut visual, leak(restore_selector(&point)));
    let rebuilding = begin_rebuild(&visual);
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    assert_eq!(
        restore_form(&view, &visual).read_with(&visual, |form, _| form.error().map(str::to_owned)),
        Some(refused.to_owned())
    );
    drop(rebuilding);

    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    let rebuilding = begin_rebuild(&visual);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(settings_error(&view, &visual).as_deref(), Some(refused));

    assert_eq!(safety_copies(), 0);
    assert_eq!(context_presets_named("Mine"), 1);
    drop(rebuilding);
}

#[cfg(unix)]
#[gpui::test]
async fn a_close_held_by_a_restore_after_a_failed_closing_backup_closes_without_another(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let diff = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let config = adamantine_config::config_path();
    let readable = std::fs::read(&config).ok();
    std::fs::write(&config, "[backup\n").expect("config is damaged");
    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    match readable {
        Some(readable) => std::fs::write(&config, readable).expect("config is restored"),
        None => std::fs::remove_file(&config).expect("config is removed"),
    }
    keys(&mut visual, "escape");
    let mut held = HeldFile::new(point_file(1));
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);
    click(&mut visual, leak(restore_selector(&diff)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| {
        input_blocked(&view, visual) && held.has_reader()
    });

    assert!(!visual.simulate_close(), "the window waits for the restore");
    held.release();

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(safety_copies(), 1, "the restore ran");
    assert_eq!(
        indexed_points_newest_first().len(),
        2,
        "no second closing backup is tried"
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_close_waiting_on_a_restore_that_loses_the_database_closes_without_a_backup(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let diff = indexed_points_newest_first().remove(0);
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);
    click(&mut visual, leak(restore_selector(&diff)));
    click(&mut visual, RESTORE_CONFIRM_SELECTOR);
    wait_until(&mut visual, |visual| {
        input_blocked(&view, visual) && held.has_reader()
    });
    // The restore cannot keep its safety copy, so it stops, and the database it leaves in
    // place no longer opens.
    let dir = adamantine_config::data_dir();
    std::fs::write(dir.join("pre_restore"), b"not a folder").expect("the folder is blocked");
    for sidecar in ["data.db-wal", "data.db-shm"] {
        std::fs::remove_file(dir.join(sidecar)).ok();
    }
    std::fs::write(dir.join("data.db"), b"not a database").expect("the database is damaged");

    assert!(!visual.simulate_close(), "the window waits for the restore");
    held.release();

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        indexed_points_newest_first().len(),
        2,
        "nothing is backed up"
    );
}

#[gpui::test]
async fn the_database_and_the_passkey_are_left_alone_while_a_reply_streams(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, &stream.api_url, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    new_blank_chat(&mut visual);
    type_message(&mut visual, "Tell me a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REPLACE_DATABASE_SELECTOR);
    assert!(!visual.did_prompt_for_paths(), "no file is asked for");
    assert_eq!(
        settings_error(&view, &visual).as_deref(),
        Some("Wait for the reply to finish before replacing the database.")
    );

    click_in_settings(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_none()));
    assert_eq!(
        settings_error(&view, &visual).as_deref(),
        Some("Wait for the reply to finish before changing the passkey.")
    );

    assert!(is_generating(&view, &visual));
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn an_archived_chains_passkey_never_reaches_the_credential_store(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (startup, archived) = archived_session_chain();
    let (_window, view, mut visual) = open_with_store(cx, startup, &store, None);
    unlock_remembering(&view, &mut visual);
    let remembered = store
        .get(&remembered_account())
        .expect("the store answers")
        .expect("the current keys are remembered");
    let unchanged = |step: &str| {
        let now = store.get(&remembered_account()).expect("the store answers");
        assert!(
            now.as_deref() == Some(&*remembered),
            "{step} leaves the entry alone"
        );
    };
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);

    click(&mut visual, leak(check_with_passkey_selector(&archived)));
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    click(&mut visual, CHAIN_PASSKEY_CHECK_SELECTOR);
    wait_for_verify_result(&view, &mut visual);
    unchanged("checking the chain");

    keys(&mut visual, "escape");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);
    click_in_settings(&mut visual, leak(restore_selector(&archived)));
    click(&mut visual, RESTORE_PASSKEY_SELECTOR);
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    submit_restore_form(&view, &mut visual);
    wait_for_restore(&view, &mut visual);
    assert_eq!(open_session_names(&view, &visual), ["From the old passkey"]);
    unchanged("restoring the chain");
}

// Replace database from file… in Settings › Data & security.

const REPLACE_QUESTION: &str = "Replace database";
const REPLACED_TOAST: &str =
    "The database is replaced. A backup point of the data it replaced was taken first.";

/// Writes a plaintext database copy, as Export database or `admc db dump` writes it, holding
/// one session with `id` named `name`. Returns the directory that holds it and its path.
fn plaintext_copy_with_session(id: &str, name: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("copy.db");
    let mut copy = Database::open(&path, None).expect("the copy is created");
    copy.insert_session(id, &adamantine_core::session::Session::default())
        .expect("session is stored");
    sessions_store::rename_session(&copy, id, name).expect("session is renamed");
    (dir, path)
}

/// Clicks Replace database from file… and answers the file dialog with `path`.
fn choose_replacement_file(visual: &mut VisualTestContext, path: &Path) {
    click(visual, REPLACE_DATABASE_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    let path = path.to_path_buf();
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        Some(vec![path])
    });
    settle_stored_work(visual);
}

/// Chooses `path` and waits for the confirmation that follows its version check.
fn ask_to_replace_with(visual: &mut VisualTestContext, path: &Path) {
    choose_replacement_file(visual, path);
    wait_until(visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
}

/// The names of the sessions in the plaintext database `bytes` holds.
fn session_names_in(bytes: &[u8]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("point.db");
    std::fs::write(&path, bytes).expect("the point is written");
    let db = Database::open(&path, None).expect("the point opens");
    sessions_store::list_sessions(&db, &DisplaySettings::new(&[], None))
        .expect("sessions list")
        .into_iter()
        .map(|session| session.name)
        .collect()
}

fn backup_index_exists() -> bool {
    backup_index_path().exists()
}

#[gpui::test]
async fn replacing_the_database_from_a_file_backs_up_first_and_reloads_under_the_current_passkey(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    let mut database = database.database;
    let id = adamantine_core::session::generate_session_id();
    database
        .insert_session(&id, &adamantine_core::session::Session::default())
        .expect("session is stored");
    sessions_store::rename_session(&database, &id, "Before").expect("session is renamed");
    drop(database);
    let (_copy_dir, copy) = plaintext_copy_with_session(&id, "From the file");
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    click_row(&mut visual, &id);
    type_message(&mut visual, "an unsent thought");
    open_settings_at(&mut visual, Section::DataSecurity);

    ask_to_replace_with(&mut visual, &copy);
    let (title, body) = last_question(&shown);
    assert_eq!(title, REPLACE_QUESTION);
    for named in [copy.display().to_string(), "replaced".to_owned()] {
        assert!(body.contains(&named), "{named:?} is not named in {body:?}");
    }
    activate_focused(&mut visual);
    assert_eq!(
        rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
        None,
        "Cancel has the focus"
    );
    assert_eq!(open_session_names(&view, &visual), ["Before"]);
    assert!(!backup_index_exists(), "nothing is backed up on Cancel");

    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(open_session_names(&view, &visual), ["From the file"]);
    assert_eq!(
        sidebar_session_ids(&view, &visual),
        std::slice::from_ref(&id)
    );
    assert_eq!(
        view.read_with(&visual, |view, _| view.open_session_id().map(str::to_owned)),
        Some(id)
    );
    assert_eq!(composer_text(&view, &visual), "an unsent thought");
    let replaced = Database::open(&dir.join("data.db"), Some(keys.db_key()))
        .expect("the replaced database opens under the current passkey");
    drop(replaced);
    let points = indexed_points_newest_first();
    assert_eq!(points.len(), 1, "one backup point is taken first");
    let point = adamantine_backup::restore::replay_point(&dir, &points[0], Some(&keys), None)
        .expect("the point replays");
    assert_eq!(session_names_in(point.plaintext()), ["Before"]);
    assert_toast_text(&shown, REPLACED_TOAST);
}

#[gpui::test]
async fn replacing_a_plaintext_directory_keeps_it_plaintext(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("kept", 1)]);
    let (_copy_dir, copy) = plaintext_copy_with_session(&ids[0], "From the file");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let names: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["From the file"], "it opens without a key");
    assert_eq!(open_session_names(&view, &visual), ["From the file"]);
    assert_eq!(indexed_points_newest_first().len(), 1);
}

#[gpui::test]
async fn a_replace_whose_sessions_cannot_be_listed_says_so_and_lists_none_of_the_old_ones(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("kept", 1)]);
    let (_copy_dir, copy) = plaintext_copy_with_session(&ids[0], "From the file");
    Database::open(&copy, None)
        .expect("the copy opens")
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE sessions;")
        .expect("the copy loses its sessions table");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let error = sidebar_error(&view, &visual).expect("the sidebar says why");
    assert!(error.contains("sessions"), "{error}");
    assert_eq!(sidebar_session_ids(&view, &visual), Vec::<String>::new());
    assert_eq!(open_id(&view, &visual), None);
}

#[gpui::test]
async fn a_copy_of_another_schema_version_is_refused_inline_before_anything_happens(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, _) = seeded_startup(&[("kept", 1)]);
    let copy_dir = tempfile::tempdir().expect("temp dir");
    let copy = copy_dir.path().join("newer.db");
    rusqlite::Connection::open(&copy)
        .expect("the copy is created")
        .execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (999);",
        )
        .expect("the copy is written");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    choose_replacement_file(&mut visual, &copy);
    wait_until(&mut visual, |visual| {
        settings_error(&view, visual).is_some()
    });

    let error = settings_error(&view, &visual).expect("the refusal is shown");
    assert!(error.contains("schema version 999"), "{error}");
    assert_eq!(questions_asked(&shown, REPLACE_QUESTION), 0);
    assert!(!backup_index_exists(), "no backup is taken");
    let names: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["kept"]);
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn a_failed_backup_leaves_the_database_untouched_and_says_why_inline(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("kept", 1)]);
    let (_copy_dir, copy) = plaintext_copy_with_session(&ids[0], "From the file");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    ask_to_replace_with(&mut visual, &copy);
    // A file where the backups directory belongs makes the backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("the file is written");

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let error = settings_error(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("The database was not replaced: the mandatory backup failed: "),
        "{error}"
    );
    let names: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["kept"]);
    assert_eq!(open_session_names(&view, &visual), ["kept"]);
}
