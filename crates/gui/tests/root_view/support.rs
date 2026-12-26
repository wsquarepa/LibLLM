//! Set-up and helpers shared by more than one module: isolated data directories, opening
//! the window, mock servers, waiting on the GUI's runtime and driving the views.
//!
//! wiremock needs a tokio reactor that GPUI's test executor lacks, so each test owns a
//! `tokio::runtime::Runtime` for its mock server and calls `cx.executor().allow_parking()`
//! before awaiting a view task that waits on the GUI's own runtime. A helper used by one
//! module stays in that module.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use adamantine_app::backup_points::back_up_now;
use adamantine_app::chat::{Clock, system_clock};
use adamantine_app::data_dir::{DEV_CHANNEL, read_salt, set_up_passkey, set_up_plaintext};
use adamantine_app::data_operation::DataOperation;
use adamantine_app::display::DisplaySettings;
use adamantine_app::import::CollisionChoice;
use adamantine_app::os_reauth::policy_install::PolicyInstaller;
use adamantine_app::os_reauth::{AppWindowSlot, OsAuthenticator, UnsupportedOsAuthenticator};
use adamantine_app::regex_rules;
use adamantine_app::remembered_device::{
    self, CredentialStore, CredentialStoreError, InMemoryCredentialStore,
};
use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{self, NewChat, SessionSummary};
use adamantine_app::settings::{Environment, NumberSetting, SettingChange};
use adamantine_app::update_check::UpdateCheck;
use adamantine_backup::index::BackupType;
use adamantine_core::character::CharacterId;
use adamantine_core::commands;
use adamantine_core::config::{
    AuthKind, BackupConfig, ComposerConfig, Config, SummarizationConfig, ThemeChoice,
};
use adamantine_core::crypto::DerivedKey;
use adamantine_core::files::{FileSummary, content_hash_hex};
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::macros::Macro;
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::DEEPSEEK_REASONING_PRESET_ID;
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
use adamantine_core::session::{Role, Session};
use adamantine_gui::app_view::{
    AppView, BackendState, FeedbackText, OPEN_COMMAND_DRAWER_KEYS, OPEN_SETTINGS_KEYS, Screen,
    observe_feedback_text, observe_path_reveals,
};
use adamantine_gui::chat_view::{
    ATTACH_SELECTOR, COMPOSER_SELECTOR, ChatView, ChatViewEvent, DRAWER_SELECTOR,
    MESSAGE_LIST_SELECTOR, NEW_MACRO_LABEL, START_CHARACTER_SELECTOR, ViewedAttachment,
    author_selector, body_selector, header_portrait_selector, shown_actions_selector,
    timestamp_selector,
};
use adamantine_gui::composer_chips::{
    ChipKind, ComposerChips, character_option_selector, chip_chevron_selector,
    sampling_option_selector,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_PROGRESS_SELECTOR, UNSAVED_CANCEL_SELECTOR,
};
use adamantine_gui::import_view::{
    IMPORT_COMMIT_SELECTOR, ImportRow, ImportView, collision_option_selector,
    collision_select_selector,
};
use adamantine_gui::keyboard::{PANE_FOCUS_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::actions::{Act, action_selector};
use adamantine_gui::library::editor::DraftHead;
use adamantine_gui::library::sampling_editor::parameter_selector;
use adamantine_gui::library::turn_prompt_preview::{PreviewSourceKind, TurnPromptPreviewPane};
use adamantine_gui::library::{
    CHANGE_PICTURE_SELECTOR, Kind, Library, object_selector, rail_selector,
};
use adamantine_gui::new_chat::{NewChatWizard, new_chat_card_selector, new_chat_persona_selector};
use adamantine_gui::panes::SIDEBAR_SELECTOR;
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_gui::screens::REMEMBER_SELECTOR;
use adamantine_gui::settings_modal::{
    AUTH_SELECTOR, REPLACE_DATABASE_SELECTOR, Row, SETTINGS_SELECTOR, Section, SettingsEvent,
    SettingsModal, THEME_SELECTOR, auth_mode_selector, backup_point_selector, number_selector,
    section_selector, settings_row_selector, theme_option_selector,
};
use adamantine_gui::sidebar::{
    LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR, SidebarEvent, row_selector,
};
use adamantine_gui::startup::{
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, ProcessInputs, init, open_main_window,
};
use adamantine_storage::db::Database;
use gpui::{
    App, AppContext as _, Background, Bounds, ClipboardItem, Context, Entity, ExternalPaths,
    FileDropEvent, Focusable as _, Global, InputEvent as _, InteractiveElement as _, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement as _, Pixels, ScaledPixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, WindowHandle, div, point, px, size,
};
use gpui_component::{Root, Theme, WindowExt as _};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::{Notify, watch};
use uuid::Uuid;
use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Points the config crate at a fresh data directory for this test's thread, so the view writes
/// its settings there and never into the real one.
pub(crate) fn isolated_data_dir() -> TempDir {
    let dir = tempfile::tempdir().expect("temp data dir");
    adamantine_config::set_data_dir(dir.path().to_path_buf()).expect("data dir override is set");
    dir
}

/// The smallest window the app allows, and one of a usual size: the two that a test of what stays
/// put is run at.
pub(crate) const NARROWEST: (f32, f32) = (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
pub(crate) const WIDE: (f32, f32) = (1200., 800.);

pub(crate) fn resize(visual: &mut VisualTestContext, (width, height): (f32, f32)) {
    visual.simulate_resize(size(px(width), px(height)));
    draw_again(visual);
}

/// A start-up whose directory is plaintext, so the view goes straight to the layout.
pub(crate) fn plaintext_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    set_up_plaintext(&dir).expect("plaintext database is created");
    launch::acquire(&Target::explicit(&dir))
}

pub(crate) fn open_app(
    cx: &mut TestAppContext,
    config: Config,
) -> (WindowHandle<Root>, Entity<AppView>) {
    open_app_with(cx, config, plaintext_startup())
}

/// A developer build, which never contacts the release API; the address is unreachable on
/// purpose so a stray request would show up as a failed check.
pub(crate) fn dev_update_check() -> UpdateCheck {
    UpdateCheck {
        api_base: "http://127.0.0.1:9".to_owned(),
        github_token: None,
        channel: DEV_CHANNEL.to_owned(),
        version: "4.0.0".to_owned(),
        commit: "abc1234".to_owned(),
    }
}

pub(crate) fn open_app_with(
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

#[cfg(unix)]
pub(crate) fn open_app_with_askpass(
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

pub(crate) fn open_app_checking(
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

pub(crate) fn open_app_in(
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
pub(crate) struct GuiInitialised;

impl Global for GuiInitialised {}

/// A clock that the apps a test opens after installing it time replies by.
pub(crate) struct TestClock(pub(crate) Clock);

impl Global for TestClock {}

pub(crate) fn open_app_configured(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    update_check: UpdateCheck,
    askpass: Option<PathBuf>,
    environment: Environment,
    store: Option<Arc<dyn CredentialStore>>,
) -> (WindowHandle<Root>, Entity<AppView>) {
    let inputs = TestInputs {
        askpass,
        environment,
        store,
        authenticator: no_os_check(),
        policy_installer: None,
    };
    open_app_authenticating(cx, config, startup, update_check, inputs)
}

/// An OS authenticator that never prompts: the check is unavailable, as on a platform without
/// one.
pub(crate) fn no_os_check() -> Arc<dyn OsAuthenticator> {
    Arc::new(UnsupportedOsAuthenticator)
}

/// The process inputs a test supplies.
pub(crate) struct TestInputs {
    pub(crate) askpass: Option<PathBuf>,
    pub(crate) environment: Environment,
    pub(crate) store: Option<Arc<dyn CredentialStore>>,
    pub(crate) authenticator: Arc<dyn OsAuthenticator>,
    pub(crate) policy_installer: Option<Arc<dyn PolicyInstaller>>,
}

/// The server of an app whose test names none. Nothing listens there, while a model server the
/// developer runs may be listening on the address the app itself defaults to.
pub(crate) const CLOSED_API_URL: &str = "http://127.0.0.1:9/v1";

pub(crate) fn open_app_authenticating(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    update_check: UpdateCheck,
    inputs: TestInputs,
) -> (WindowHandle<Root>, Entity<AppView>) {
    let (window, view) = start_app(cx, config, startup, update_check, inputs);
    if view.read_with(cx, |view, _| matches!(view.screen(), Screen::Opening)) {
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        wait_until(&mut visual, |visual| is_idle(&view, visual));
    }
    (window, view)
}

/// Opens the window before the foreground handles the result of opening the database.
pub(crate) fn start_app(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    update_check: UpdateCheck,
    TestInputs {
        askpass,
        environment,
        store,
        authenticator,
        policy_installer,
    }: TestInputs,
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
        environment: environment.with_fallback_api_url(CLOSED_API_URL.to_owned()),
        askpass,
        credential_store: store,
        authenticator,
        prompt_owner: AppWindowSlot::default(),
        policy_installer,
        clock,
    };
    // The app reads the file again once the directory is open, so it must hold what the app
    // starts with.
    let config_path = adamantine_config::config_path();
    let fields = |config| serde_json::to_value(config).expect("a config serializes");
    let is_default = fields(&config) == fields(&Config::default());
    if !is_default && !config_path.exists() {
        adamantine_config::save(&config).expect("the config is saved");
    }
    let opening = cx.update(|cx| open_main_window(cx, config, startup, update_check, inputs));
    let window = cx
        .foreground_executor()
        .block_test(opening)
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

pub(crate) const MOCK_MODEL: &str = "mock-model";
pub(crate) const MOCK_CONTEXT_SIZE: usize = 4096;

/// Starts the mock on a runtime the test owns: wiremock needs a tokio reactor, which GPUI's test
/// executor does not provide. The runtime must outlive the test so the server keeps serving.
pub(crate) fn start_mock_backend(runtime: &Runtime) -> MockServer {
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

pub(crate) fn backend(view: &Entity<AppView>, visual: &VisualTestContext) -> BackendState {
    view.read_with(visual, |view, _| view.backend().clone())
}

pub(crate) fn saved_config() -> Config {
    adamantine_config::load().expect("saved config loads")
}

pub(crate) fn open_visual_app(
    cx: &mut TestAppContext,
    config: Config,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let (window, view) = open_app(cx, config);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    (window, view, visual)
}

pub(crate) fn draw_again(visual: &mut VisualTestContext) {
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
}

/// Draws the window, then runs what that frame left for the next one, as a Summary that records
/// whether its text was cut does, and draws again.
pub(crate) fn draw_next_frame(visual: &mut VisualTestContext) {
    draw_again(visual);
    visual.update(|window, cx| window.simulate_next_frame(cx));
    draw_again(visual);
}

pub(crate) fn rendered(
    visual: &mut VisualTestContext,
    selector: &'static str,
) -> Option<Bounds<Pixels>> {
    visual.debug_bounds(selector)
}

pub(crate) fn toast_count(visual: &mut VisualTestContext) -> usize {
    visual.update(|window, cx| window.notifications(cx).len())
}

pub(crate) fn capture_feedback(cx: &mut TestAppContext) -> Rc<RefCell<Vec<FeedbackText>>> {
    let shown = Rc::new(RefCell::new(Vec::new()));
    let captured = shown.clone();
    cx.update(|cx| observe_feedback_text(cx, move |text| captured.borrow_mut().push(text)));
    shown
}

pub(crate) fn assert_toast_text(shown: &RefCell<Vec<FeedbackText>>, text: &str) {
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Toast(text.to_owned().into()))
    );
}

pub(crate) fn assert_toast_mentions(shown: &RefCell<Vec<FeedbackText>>, fragments: &[&str]) {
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

/// The body of the question asked last, or an empty text when a report followed it.
pub(crate) fn last_question(shown: &RefCell<Vec<FeedbackText>>) -> String {
    match shown.borrow().last() {
        Some(FeedbackText::Question { body, .. }) => body.to_string(),
        _ => String::new(),
    }
}

/// Closes the window, waits until that is answered by a question or the window is gone, and returns
/// the question.
pub(crate) fn close_and_wait_for_the_question(
    visual: &mut VisualTestContext,
    shown: &RefCell<Vec<FeedbackText>>,
) -> String {
    shown.borrow_mut().clear();
    assert!(!visual.simulate_close(), "the window stays open");
    wait_for_the_question(visual, shown)
}

pub(crate) fn wait_for_the_question(
    visual: &mut VisualTestContext,
    shown: &RefCell<Vec<FeedbackText>>,
) -> String {
    wait_until(visual, |visual| {
        visual.windows().is_empty() || rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    last_question(shown)
}

pub(crate) fn assert_report_text(
    shown: &RefCell<Vec<FeedbackText>>,
    title: &str,
    fragments: &[&str],
) {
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

pub(crate) fn advance_feedback_clock(visual: &VisualTestContext, duration: Duration) {
    visual.executor().advance_clock(duration);
    visual.run_until_parked();
}

/// Fails unless the one notification shown is still there after its button was pressed.
pub(crate) fn assert_toast_stays(visual: &mut VisualTestContext) {
    // One that closes is gone once it has finished disappearing.
    advance_feedback_clock(visual, Duration::from_secs(1));
    assert_eq!(toast_count(visual), 1, "the notification stays");
}

/// Lets `seconds` go by one at a time, as a timer that starts the next one needs.
pub(crate) fn wait_seconds(visual: &VisualTestContext, seconds: u32) {
    for _ in 0..seconds {
        advance_feedback_clock(visual, Duration::from_secs(1));
    }
}

pub(crate) fn change_setting(
    cx: &mut TestAppContext,
    window: gpui::AnyWindowHandle,
    view: &Entity<AppView>,
    change: SettingChange,
) {
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.change_setting(change, window, cx));
    })
    .expect("the window is open");
}

pub(crate) fn set_theme(cx: &mut TestAppContext, view: &Entity<AppView>, choice: ThemeChoice) {
    let [window] = cx.windows()[..] else {
        panic!("more than one window is open");
    };
    change_setting(cx, window, view, SettingChange::Theme(choice));
    settle_config_writes(cx);
}

/// The theme choice that names the custom theme `name`.
pub(crate) fn custom(name: &str) -> ThemeChoice {
    ThemeChoice::try_from(name.to_owned()).expect("the test theme name is a valid choice")
}

/// Writes `theme` into the data directory's themes folder as a theme set holding only it, under
/// its name. Call after the directory is set up: a folder there beforehand makes it look foreign.
pub(crate) fn write_theme(theme: Value) {
    let name = theme["name"].as_str().expect("the test theme has a name");
    let folder = adamantine_config::data_dir().join("themes");
    std::fs::create_dir_all(&folder).expect("the themes folder is created");
    let set = json!({ "name": "Test themes", "themes": [theme] });
    std::fs::write(folder.join(format!("{name}.json")), set.to_string())
        .expect("the theme file is written");
}

/// Opens the window over a plaintext directory whose themes folder holds `themes`.
pub(crate) fn open_with_themes(
    cx: &mut TestAppContext,
    config: Config,
    themes: impl IntoIterator<Item = Value>,
) -> (Entity<AppView>, VisualTestContext) {
    let startup = plaintext_startup();
    for theme in themes {
        write_theme(theme);
    }
    open_visual_app_with_config(cx, config, startup)
}

/// Picks `choice` in the Appearance theme select of the open Settings.
pub(crate) fn pick_theme(visual: &mut VisualTestContext, choice: &ThemeChoice) {
    pick(visual, THEME_SELECTOR, theme_option_selector(choice));
}

pub(crate) const PASSKEY: &str = "correct horse battery staple";
pub(crate) const WAIT_STEP: Duration = Duration::from_millis(5);
pub(crate) const WAIT_STEPS: u32 = 2000;

pub(crate) fn passkey(text: &str) -> zeroize::Zeroizing<String> {
    zeroize::Zeroizing::new(text.to_owned())
}

pub(crate) fn open_visual_app_with(
    cx: &mut TestAppContext,
    startup: Startup,
) -> (Entity<AppView>, VisualTestContext) {
    open_visual_app_with_config(cx, Config::default(), startup)
}

pub(crate) fn open_visual_app_with_config(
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
pub(crate) fn wait_until(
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

/// Gives work that runs off the UI thread time to end and be answered. For an answer the app
/// drops, which leaves nothing to observe and so nothing to wait for (D-60).
pub(crate) fn let_dropped_work_end(visual: &mut VisualTestContext) {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        visual.run_until_parked();
    }
}

/// [`wait_until`] that runs one task at a time, and tells `done` whether there was one to run.
pub(crate) fn wait_until_ticking(
    visual: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext, bool) -> bool,
) {
    let mut idle_steps = 0;
    while idle_steps < WAIT_STEPS {
        let ran = visual.executor().tick();
        if done(visual, ran) {
            return;
        }
        if !ran {
            idle_steps += 1;
            std::thread::sleep(WAIT_STEP);
        }
    }
    panic!("the view did not settle within {WAIT_STEPS} polls");
}

pub(crate) fn is_idle(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    !view.read_with(visual, |view, cx| view.is_busy(cx))
}

pub(crate) fn encrypted_dir_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    launch::acquire(&Target::explicit(&dir))
}

pub(crate) fn first_run_startup() -> Startup {
    launch::acquire(&Target::explicit(adamantine_config::data_dir()))
}

pub(crate) fn unlock_screen(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<adamantine_gui::screens::UnlockScreen> {
    view.read_with(visual, |view, _| match view.screen() {
        Screen::Unlock(screen) => screen.clone(),
        _ => panic!("the unlock screen is not showing"),
    })
}

pub(crate) fn first_run_screen(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<adamantine_gui::screens::FirstRunScreen> {
    view.read_with(visual, |view, _| match view.screen() {
        Screen::FirstRun(screen) => screen.clone(),
        _ => panic!("the first-run screen is not showing"),
    })
}

pub(crate) fn showing_layout(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| matches!(view.screen(), Screen::Main))
}

/// Waits for the layout and for the first listing, before which the chat pane is blank.
pub(crate) fn wait_for_layout(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| showing_layout(view, visual));
    settle_stored_work(visual);
}

pub(crate) fn unlock_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    unlock_screen(view, visual).read_with(visual, |screen, _| screen.error().map(str::to_owned))
}

pub(crate) fn stored_sessions() -> Vec<SessionSummary> {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    sessions_store::list_sessions(&db, &DisplaySettings::new(&[], None)).expect("sessions list")
}

/// A plaintext start-up whose database already holds one session per entry of `seeds`, oldest
/// first, as `(name, message count)`. Returns the ids in the same order.
pub(crate) fn seeded_startup(seeds: &[(&str, usize)]) -> (Startup, Vec<String>) {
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
            db.insert_session(&id, &session, None)
                .expect("session is stored");
            sessions_store::rename_session(&db, &id, name).expect("session is renamed");
            id
        })
        .collect();
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), ids)
}

/// Writes an executable `/bin/sh` askpass program that runs `body` into `dir`.
///
/// A child process does the writing. Were this process to hold a writable descriptor to the
/// script, a test forking on another thread would inherit it, and executing the script would
/// fail with "Text file busy" until that fork had run its own program.
#[cfg(unix)]
pub(crate) fn askpass_script(dir: &Path, body: &str) -> PathBuf {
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

/// Whether a quad outlined in the theme's ring colour is drawn over exactly `selector`.
pub(crate) fn outlined(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    draw_again(visual);
    let element = bounds_of(visual, selector);
    visual.update(|window, cx| {
        let ring = Theme::global(cx).ring;
        let element = element.scale(window.scale_factor());
        window.painted_quads().into_iter().any(|quad| {
            quad.border_color == ring
                && quad.border_widths.top > ScaledPixels(0.)
                && quad.bounds == element
        })
    })
}

pub(crate) fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

pub(crate) fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"));
    visual.simulate_click(bounds.center(), Modifiers::none());
    settle_stored_work(visual);
}

/// Clicks `selector` and runs none of the tasks the click starts, so that
/// [`step_until_dialog`] sees each state a frame could be drawn from.
pub(crate) fn click_without_running_tasks(visual: &mut VisualTestContext, selector: &'static str) {
    let position = bounds_of(visual, selector).center();
    visual.update(|window, cx| {
        let down = MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..MouseDownEvent::default()
        };
        window.dispatch_event(down.to_platform_input(), cx);
    });
    visual.update(|window, cx| {
        let up = MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        window.dispatch_event(up.to_platform_input(), cx);
    });
}

/// Runs one task at a time until a dialog is open, then draws the frame it opened in, without
/// running anything more.
pub(crate) fn step_until_dialog(visual: &mut VisualTestContext) {
    for _ in 0..WAIT_STEPS {
        if dialog_open(visual) {
            visual.update(|window, cx| window.draw(cx).clear(cx));
            return;
        }
        if !visual.executor().tick() {
            std::thread::sleep(WAIT_STEP);
        }
    }
    panic!("no dialog opened within {WAIT_STEPS} steps");
}

/// Types with the keyboard where the app left it and checks that the text reaches the composer.
pub(crate) fn assert_typing_reaches_the_composer(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) {
    let before = composer_text(view, visual);
    type_text(visual, "Hello");
    assert_eq!(composer_text(view, visual), format!("{before}Hello"));
}

/// Presses the sidebar's Library button.
pub(crate) fn press_library_button(visual: &mut VisualTestContext) {
    click(visual, LIBRARY_BUTTON_SELECTOR);
}

/// Presses the sidebar's New session button.
pub(crate) fn press_new_chat_button(visual: &mut VisualTestContext) {
    click(visual, NEW_CHAT_SELECTOR);
}

pub(crate) fn click_row(visual: &mut VisualTestContext, id: &str) {
    click(visual, leak(row_selector(id)));
}

pub(crate) fn double_click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = rendered(visual, selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"))
        .center();
    for click_count in [1, 2] {
        click_at(visual, position, click_count);
    }
    settle_stored_work(visual);
}

/// Clicks `position` as the `click_count`th click of a quick series.
pub(crate) fn click_at(
    visual: &mut VisualTestContext,
    position: gpui::Point<Pixels>,
    click_count: usize,
) {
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

pub(crate) fn open_id(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, _| view.open_session_id().map(str::to_owned))
}

pub(crate) fn listed_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .sessions()
            .iter()
            .map(|summary| summary.name.clone())
            .collect()
    })
}

pub(crate) fn chat_shows(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<(String, usize)> {
    view.read_with(visual, |view, cx| {
        view.chat()
            .read(cx)
            .shown()
            .map(|shown| (shown.name.clone(), shown.message_count))
    })
}

pub(crate) fn dialog_open(visual: &mut VisualTestContext) -> bool {
    visual.update(|window, cx| window.has_active_dialog(cx))
}

pub(crate) const OPENED_SINCE_SELECTOR: &str = "opened-since";

/// Opens a dialog over whatever is open, as a toast's Details does.
pub(crate) fn open_dialog_on_top(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.open_dialog(cx, |dialog, _, _| {
            dialog.child(div().debug_selector(|| OPENED_SINCE_SELECTOR.to_owned()))
        });
    });
}

/// The reason the last question whose work did not happen gave for it.
pub(crate) fn question_error(shown: &RefCell<Vec<FeedbackText>>) -> Option<String> {
    shown.borrow().iter().rev().find_map(|text| match text {
        FeedbackText::Report { body, .. } => Some(body.to_string()),
        _ => None,
    })
}

/// Presses the main button of the open question that asks for a passkey, and waits until the
/// passkey is checked.
pub(crate) fn submit_passkey_question(visual: &mut VisualTestContext) {
    click(visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(visual, |visual| {
        rendered(visual, CONFIRM_PROGRESS_SELECTOR).is_none()
    });
}

/// Lets the app run until the closing backup holds its data operation, and not until it is taken.
pub(crate) fn wait_for_the_closing_backup_to_begin(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) {
    while view.read_with(visual, |view, _| view.data_operations().running())
        != Some(DataOperation::Backup)
    {
        assert!(visual.executor().tick(), "the backup begins");
    }
}

/// Makes the next closing backup end without a snapshot, which would wait for a held write lock.
pub(crate) fn turn_backups_off_in_the_config_file() {
    std::fs::write(
        adamantine_config::config_path(),
        "[backup]\nenabled = false\n",
    )
    .expect("the config is written");
}

/// Lets the app run until the closing backup is over, with the window kept open by a write.
pub(crate) fn wait_for_the_closing_backup_to_end(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) {
    wait_until(visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running())
            .is_none()
    });
}

pub(crate) fn ask_to_delete(view: &Entity<AppView>, visual: &mut VisualTestContext, id: &str) {
    let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
    visual.update(|window, cx| {
        sidebar.update(cx, |sidebar, cx| sidebar.request_delete(id, window, cx));
    });
    visual.run_until_parked();
}

pub(crate) fn bounds_of(visual: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"))
}

/// Closes the window and drops the view, which releases the data directory's writer lock.
pub(crate) fn close_app(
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

pub(crate) fn relaunch(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let dir = adamantine_config::data_dir();
    let startup = launch::acquire(&Target::explicit(&dir));
    open_visual_app_with_config(cx, saved_config(), startup)
}

pub(crate) const BEARER_TOKEN: &str = "s3cret";

pub(crate) fn mock_backend_url(server: &MockServer) -> String {
    format!("{}/v1", server.uri())
}

pub(crate) fn mock_models(runtime: &Runtime, server: &MockServer, response: ResponseTemplate) {
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(response)
            .mount(server),
    );
}

pub(crate) const CHAT_NAME: &str = "Chat";

pub(crate) fn sse_line(token: &str) -> String {
    format!("data: {}\n\n", json!({ "choices": [{ "text": token }] }))
}

pub(crate) fn sse_body(tokens: &[&str]) -> String {
    let mut body: String = tokens.iter().map(|token| sse_line(token)).collect();
    body.push_str(STREAM_DONE);
    body
}

/// A streamed completion served over a raw socket, because the mock server answers a request in
/// one piece. Each phase of the body is written when the test calls [`ScriptedStream::release`]
/// (the first as soon as the request arrives), so a test can look at the view between parts.
pub(crate) struct ScriptedStream {
    pub(crate) api_url: String,
    next_phase: Arc<Notify>,
    client_left: Arc<AtomicBool>,
    following_prompt: Arc<std::sync::Mutex<Option<String>>>,
}

const STREAM_DONE: &str = "data: [DONE]\n\n";

impl ScriptedStream {
    pub(crate) fn start(runtime: &Runtime, phases: Vec<Vec<String>>) -> Self {
        Self::ending_with(runtime, phases, STREAM_DONE)
    }

    /// A stream that ends with an error of the server in place of the end of the reply.
    pub(crate) fn failing(runtime: &Runtime, phases: Vec<Vec<String>>) -> Self {
        Self::ending_with(
            runtime,
            phases,
            "data: {\"error\":{\"message\":\"Model disconnected\"}}\n\n",
        )
    }

    fn ending_with(runtime: &Runtime, phases: Vec<Vec<String>>, ending: &'static str) -> Self {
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
            ending,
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

    async fn serve(
        listener: TcpListener,
        phases: Vec<Vec<String>>,
        ending: &'static str,
        next_phase: Arc<Notify>,
        client_left: Arc<AtomicBool>,
        following_prompt: Arc<std::sync::Mutex<Option<String>>>,
    ) {
        let (mut socket, _) = accept_completion(&listener).await;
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
            let framed = format!("{:x}\r\n{ending}\r\n0\r\n\r\n", ending.len());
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
        let (mut socket, mut request) = accept_completion(&listener).await;
        let prompt = read_prompt(&mut socket, &mut request).await;
        *following_prompt.lock().expect("the prompt is not poisoned") = Some(prompt);
        std::future::pending::<()>().await;
    }

    /// The prompt of the request that followed the one the client left, once it has arrived.
    pub(crate) fn following_prompt(&self) -> Option<String> {
        self.following_prompt
            .lock()
            .expect("the prompt is not poisoned")
            .clone()
    }

    /// Lets the server write its next phase, or end the body once every phase is written.
    pub(crate) fn release(&self) {
        self.next_phase.notify_one();
    }

    pub(crate) fn client_left(&self) -> bool {
        self.client_left.load(Ordering::SeqCst)
    }
}

/// Streamed completions served over a raw socket one request after another, as a group's turn
/// chain asks for them. Each reply's text is written as soon as its request arrives, and the
/// reply ends when the test calls [`ScriptedReplies::release`]; a request after the last reply
/// is counted and left unanswered.
pub(crate) struct ScriptedReplies {
    pub(crate) api_url: String,
    release: Arc<Notify>,
    requests: Arc<AtomicUsize>,
}

impl ScriptedReplies {
    pub(crate) fn start(runtime: &Runtime, replies: &[&str]) -> Self {
        let release = Arc::new(Notify::new());
        let requests = Arc::new(AtomicUsize::new(0));
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let replies = replies.iter().map(|reply| (*reply).to_owned()).collect();
        runtime.spawn(Self::serve(
            listener,
            replies,
            release.clone(),
            requests.clone(),
        ));
        Self {
            api_url,
            release,
            requests,
        }
    }

    async fn serve(
        listener: TcpListener,
        replies: Vec<String>,
        release: Arc<Notify>,
        requests: Arc<AtomicUsize>,
    ) {
        for reply in replies {
            let (socket, _) = accept_completion(&listener).await;
            requests.fetch_add(1, Ordering::SeqCst);
            // A closed connection makes the client ask for the next reply on a new one.
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                        transfer-encoding: chunked\r\nconnection: close\r\n\r\n";
            let (mut reader, mut writer) = socket.into_split();
            let chunk = sse_line(&reply);
            let written = format!("{head}{:x}\r\n{chunk}\r\n", chunk.len());
            writer
                .write_all(written.as_bytes())
                .await
                .expect("the reply is written");
            let disconnected = async move {
                let mut buffer = [0u8; 64];
                while reader.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
            };
            tokio::select! {
                () = disconnected => {}
                () = release.notified() => {
                    let framed =
                        format!("{:x}\r\n{STREAM_DONE}\r\n0\r\n\r\n", STREAM_DONE.len());
                    writer
                        .write_all(framed.as_bytes())
                        .await
                        .expect("the end is written");
                }
            }
        }
        let mut unanswered = Vec::new();
        loop {
            let (socket, _) = accept_completion(&listener).await;
            requests.fetch_add(1, Ordering::SeqCst);
            unanswered.push(socket);
        }
    }

    /// Ends the reply being written.
    pub(crate) fn release(&self) {
        self.release.notify_one();
    }

    /// How many completion requests have arrived.
    pub(crate) fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

/// The connection that asks for a completion. Anything else, such as the app's probes, is
/// told there is no such endpoint.
async fn accept_completion(listener: &TcpListener) -> (TcpStream, Vec<u8>) {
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
            .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await
            .expect("the refusal is written");
    }
}

/// Reads the rest of `request`, whose head is complete, and returns the prompt in its body.
async fn read_prompt(socket: &mut TcpStream, request: &mut Vec<u8>) -> String {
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

/// A summary endpoint, for `[summarization] api_url`, that holds every request until
/// [`HeldSummaries::release`] and then answers each with [`SUMMARY`], so a test acts while
/// condensing waits on its summary instead of racing a delay.
pub(crate) struct HeldSummaries {
    pub(crate) api_url: String,
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
    released: watch::Sender<bool>,
}

impl HeldSummaries {
    pub(crate) fn start(runtime: &Runtime) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (released, waiting) = watch::channel(false);
        runtime.spawn(Self::serve(listener, prompts.clone(), waiting));
        Self {
            api_url,
            prompts,
            released,
        }
    }

    async fn serve(
        listener: TcpListener,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
        released: watch::Receiver<bool>,
    ) {
        loop {
            let (mut socket, mut request) = accept_completion(&listener).await;
            let prompts = prompts.clone();
            let mut released = released.clone();
            tokio::spawn(async move {
                let prompt = read_prompt(&mut socket, &mut request).await;
                prompts
                    .lock()
                    .expect("the prompts are not poisoned")
                    .push(prompt);
                if released.wait_for(|released| *released).await.is_err() {
                    // The test ended without releasing it.
                    return;
                }
                let body = json!({ "choices": [{ "text": SUMMARY }] }).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                // A condensing that was cancelled has closed the connection already, and that is
                // what the test checks instead.
                socket.write_all(response.as_bytes()).await.ok();
            });
        }
    }

    /// The prompts of the summary requests received so far, oldest first.
    pub(crate) fn prompts(&self) -> Vec<String> {
        self.prompts
            .lock()
            .expect("the prompts are not poisoned")
            .clone()
    }

    /// Answers every request held so far, and every later one at once.
    pub(crate) fn release(&self) {
        self.released.send_replace(true);
    }
}

/// Passes requests on to a mock server and holds its replies to some of them until
/// [`HeldReplies::release`], so a test acts while a request waits instead of racing a delay. The
/// mock server records a held request as it arrives, and every other request is answered
/// meanwhile.
pub(crate) struct HeldReplies {
    pub(crate) api_url: String,
    released: watch::Sender<bool>,
    abandoned: Arc<AtomicBool>,
}

impl HeldReplies {
    /// `holds` picks the requests whose replies are held from their whole text, head and body.
    pub(crate) fn start(
        runtime: &Runtime,
        server: &MockServer,
        holds: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("port is bound");
        let api_url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let (released, waiting) = watch::channel(false);
        let server = *server.address();
        let holds = Arc::new(holds);
        let abandoned = Arc::new(AtomicBool::new(false));
        let gave_up = abandoned.clone();
        runtime.spawn(async move {
            loop {
                let (client, _) = listener.accept().await.expect("client connects");
                let (holds, released) = (holds.clone(), waiting.clone());
                let gave_up = gave_up.clone();
                tokio::spawn(async move {
                    // A client that gives up on its request closes the connection at any point,
                    // and some tests make it do so.
                    Self::pass_on(client, server, &*holds, released, &gave_up)
                        .await
                        .ok();
                });
            }
        });
        Self {
            api_url,
            released,
            abandoned,
        }
    }

    /// Answers the one request of `client`'s connection with the reply of `server`.
    async fn pass_on(
        mut client: TcpStream,
        server: SocketAddr,
        holds: &(impl Fn(&str) -> bool + Sync),
        mut released: watch::Receiver<bool>,
        abandoned: &AtomicBool,
    ) -> std::io::Result<()> {
        let request = read_request(&mut client).await?;
        // Asking for the connection to be closed makes the end of the reply its end, and the
        // reply says the same to the client.
        let (first_line, rest) = request.split_once("\r\n").expect("the head has lines");
        let mut upstream = TcpStream::connect(server).await?;
        upstream
            .write_all(format!("{first_line}\r\nconnection: close\r\n{rest}").as_bytes())
            .await?;
        let mut reply = Vec::new();
        upstream.read_to_end(&mut reply).await?;
        if holds(&request) {
            let mut closed = [0];
            tokio::select! {
                // A client that left before the release counts as gone, even if both are seen at
                // once.
                biased;
                // The client sends nothing after its one request, so a read ends as it leaves.
                _ = client.read(&mut closed) => {
                    abandoned.store(true, Ordering::SeqCst);
                    return Ok(());
                }
                outcome = released.wait_for(|released| *released) => {
                    if outcome.is_err() {
                        // The test ended without releasing it.
                        return Ok(());
                    }
                }
            }
        }
        client.write_all(&reply).await
    }

    /// Whether a client gave up on a request while its reply was held, as one with a timeout does
    /// on a machine slow enough.
    pub(crate) fn abandoned(&self) -> bool {
        self.abandoned.load(Ordering::SeqCst)
    }

    /// Passes on every reply held so far, and every later one at once.
    pub(crate) fn release(&self) {
        self.released.send_replace(true);
    }
}

/// Reads one request, whose body is as long as its head says.
async fn read_request(client: &mut TcpStream) -> std::io::Result<String> {
    let mut request = Vec::new();
    loop {
        if client.read_buf(&mut request).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let Some(head) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let body = String::from_utf8_lossy(&request[..head])
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, length)| {
                length.trim().parse().expect("the length is a number")
            });
        if request.len() >= head + 4 + body {
            return Ok(String::from_utf8(request).expect("the request is text"));
        }
    }
}

pub(crate) fn phase(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|token| (*token).to_owned()).collect()
}

pub(crate) fn mount_completions(
    runtime: &Runtime,
    server: &MockServer,
    response: ResponseTemplate,
) {
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(response)
            .mount(server),
    );
}

pub(crate) fn models_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": MOCK_MODEL }] }))
}

/// Opens a plaintext directory whose config already points at `server`.
pub(crate) fn open_pointing_at(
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

pub(crate) fn open_settings(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes(OPEN_SETTINGS_KEYS);
    visual.run_until_parked();
}

/// Opens Settings and shows `section`.
pub(crate) fn open_settings_at(visual: &mut VisualTestContext, section: Section) {
    open_settings(visual);
    click(visual, section_selector(section));
}

pub(crate) fn settings_modal(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<SettingsModal> {
    view.read_with(visual, |view, _| {
        view.settings_modal().cloned().expect("Settings is open")
    })
}

pub(crate) fn choose_auth(visual: &mut VisualTestContext, kind: AuthKind) {
    pick(visual, AUTH_SELECTOR, auth_mode_selector(kind).to_owned());
}

pub(crate) fn row_shown(visual: &mut VisualTestContext, row: Row) -> bool {
    rendered(visual, leak(settings_row_selector(row))).is_some()
}

pub(crate) fn breadcrumb(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    settings_modal(view, visual).read_with(visual, |settings, cx| settings.breadcrumb(cx))
}

pub(crate) fn settings_has_focus(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let settings = settings_modal(view, visual);
    visual.update(|window, cx| {
        settings
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    })
}

pub(crate) fn type_into(visual: &mut VisualTestContext, selector: &'static str, text: &str) {
    click(visual, selector);
    visual.simulate_keystrokes(SELECT_ALL_KEYS);
    visual.simulate_keystrokes("backspace");
    visual.simulate_input(text);
    visual.simulate_keystrokes("enter");
    settle_stored_work(visual);
}

pub(crate) fn in_memory_store() -> Arc<InMemoryCredentialStore> {
    Arc::new(InMemoryCredentialStore::new())
}

/// A credential store that stores nothing until the user has answered its prompt, as a locked
/// keyring does.
#[derive(Debug)]
pub(crate) struct LockedStore {
    entries: InMemoryCredentialStore,
    asked: AtomicBool,
    answer: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl LockedStore {
    pub(crate) fn new() -> (Arc<Self>, std::sync::mpsc::Sender<()>) {
        let (unlock, answer) = std::sync::mpsc::channel();
        let store = Self {
            entries: InMemoryCredentialStore::new(),
            asked: AtomicBool::new(false),
            answer: std::sync::Mutex::new(answer),
        };
        (Arc::new(store), unlock)
    }

    pub(crate) fn has_asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
}

impl CredentialStore for LockedStore {
    fn get(
        &self,
        account: &str,
    ) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, CredentialStoreError> {
        self.entries.get(account)
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), CredentialStoreError> {
        self.asked.store(true, Ordering::SeqCst);
        // A dropped sender answers too, so a failing test does not leave the thread waiting.
        let _answered = self.answer.lock().expect("one prompt at a time").recv();
        self.entries.set(account, secret)
    }

    fn delete(&self, account: &str) -> Result<(), CredentialStoreError> {
        self.entries.delete(account)
    }
}

/// A config whose directory has a remembered device, which is when the credential store is used.
pub(crate) fn remembering_config() -> Config {
    let mut config = Config::default();
    config.unlock.remember_device = true;
    config
}

pub(crate) fn open_with_store(
    cx: &mut TestAppContext,
    startup: Startup,
    store: &Arc<InMemoryCredentialStore>,
    askpass: Option<PathBuf>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    open_with_config(cx, Config::default(), startup, store, askpass)
}

pub(crate) fn open_with_config(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    store: &Arc<InMemoryCredentialStore>,
    askpass: Option<PathBuf>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let store: Arc<dyn CredentialStore> = store.clone();
    let inputs = TestInputs {
        askpass,
        environment: Environment::default(),
        store: Some(store),
        authenticator: no_os_check(),
        policy_installer: None,
    };
    open_visual_authenticating(cx, config, startup, inputs)
}

/// Opens the app with `inputs` and draws it.
pub(crate) fn open_visual_authenticating(
    cx: &mut TestAppContext,
    config: Config,
    startup: Startup,
    inputs: TestInputs,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let (window, view) = open_app_authenticating(cx, config, startup, dev_update_check(), inputs);
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (window, view, visual)
}

pub(crate) fn relaunch_with_store(
    cx: &mut TestAppContext,
    store: &Arc<InMemoryCredentialStore>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    relaunch_authenticating(cx, store, no_os_check(), None)
}

/// Launches the app again on the saved config with `store`, `authenticator` and `askpass`.
pub(crate) fn relaunch_authenticating(
    cx: &mut TestAppContext,
    store: &Arc<InMemoryCredentialStore>,
    authenticator: Arc<dyn OsAuthenticator>,
    askpass: Option<PathBuf>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    relaunch_with_inputs(cx, store, authenticator, askpass, None)
}

/// Launches the app again on the saved config with `store`, `authenticator`, `askpass` and
/// `policy_installer`.
pub(crate) fn relaunch_with_inputs(
    cx: &mut TestAppContext,
    store: &Arc<InMemoryCredentialStore>,
    authenticator: Arc<dyn OsAuthenticator>,
    askpass: Option<PathBuf>,
    policy_installer: Option<Arc<dyn PolicyInstaller>>,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let startup = launch::acquire(&Target::explicit(adamantine_config::data_dir()));
    assert!(
        matches!(startup, Startup::Ready(_)),
        "the app closed before still holds the data directory"
    );
    let store: Arc<dyn CredentialStore> = store.clone();
    let inputs = TestInputs {
        askpass,
        environment: Environment::default(),
        store: Some(store),
        authenticator,
        policy_installer,
    };
    open_visual_authenticating(cx, saved_config(), startup, inputs)
}

pub(crate) fn remembered_account() -> String {
    remembered_device::account(&adamantine_config::data_dir()).expect("the directory resolves")
}

pub(crate) fn remembered_entry_exists(store: &InMemoryCredentialStore) -> bool {
    store
        .get(&remembered_account())
        .expect("the store answers")
        .is_some()
}

/// Unlocks with the typed passkey while "Remember on this device" is checked, and waits until the
/// device is remembered or the app says why not.
pub(crate) fn unlock_remembering(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    click(visual, REMEMBER_SELECTOR);
    assert!(unlock_screen(view, visual).read_with(visual, |screen, _| screen.remember()));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_for_layout(view, visual);
    wait_until_remembered(visual);
}

/// Waits until a device not remembered before is remembered, or the app says why not, which can
/// be after the layout shows. An app closed before then either forgets the device again or, while
/// the setting is being saved, still holds the writer lock, so that a launch hands over to it.
pub(crate) fn wait_until_remembered(visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        adamantine_config::load().is_ok_and(|config| config.unlock.remember_device)
            || toast_count(visual) > 0
    });
    settle_stored_work(visual);
}

/// The ids of the backup points `index.json` holds, newest first.
pub(crate) fn indexed_points_newest_first() -> Vec<String> {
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
pub(crate) fn listed_points(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<(String, String)> {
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

pub(crate) fn backup_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual)
        .read_with(visual, |settings, _| settings.status_text(Row::BackUpNow))
}

pub(crate) fn automatic_backups_off() -> Config {
    Config {
        backup: BackupConfig {
            enabled: false,
            ..BackupConfig::default()
        },
        ..Config::default()
    }
}

/// Starts Back up now without running the executor, which leaves the backup waiting on the
/// background queue until something does.
pub(crate) fn start_back_up_now(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let modal = settings_modal(view, visual);
    visual.update(|_, cx| modal.update(cx, |_, cx| cx.emit(SettingsEvent::BackUpNow)));
}

pub(crate) fn rekey_journal_path() -> PathBuf {
    adamantine_backup::rekey::journal_path(&adamantine_config::data_dir().join("backups"))
}

/// An encrypted directory holding one point under [`PASSKEY`] and a passkey change to
/// [`NEW_PASSKEY`] interrupted after it wrote its journal, before the database was rekeyed:
/// unlocking with [`PASSKEY`] rolls it back.
pub(crate) fn interrupted_passkey_change_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let new_keys = derived_keys(NEW_PASSKEY);
    adamantine_backup::rekey::prepare_rekey(&dir, &keys, &new_keys).expect("the change begins");
    launch::acquire(&Target::explicit(&dir))
}

/// The keys `text` derives with the isolated data directory's salt.
pub(crate) fn derived_keys(text: &str) -> adamantine_core::crypto::KeySet {
    let salt = read_salt(&adamantine_config::data_dir()).expect("the salt reads");
    adamantine_core::crypto::derive_key_set(passkey(text), &salt).expect("the keys derive")
}

/// The height of Settings' header, which its rows scroll under.
const SETTINGS_HEADER_HEIGHT: Pixels = px(56.);

/// Scrolls the rows of Settings until `selector` is inside the dialog, then clicks it. Scrolling
/// leaves the focus where it was.
pub(crate) fn click_in_settings(visual: &mut VisualTestContext, selector: &'static str) {
    scroll_settings_to(visual, selector);
    click(visual, selector);
}

/// Scrolls Settings until all of the control named `selector` is in view.
pub(crate) fn scroll_settings_to(visual: &mut VisualTestContext, selector: &'static str) {
    let dialog = rendered(visual, SETTINGS_SELECTOR).expect("Settings is open");
    let rows = point(dialog.right() - px(40.), dialog.center().y);
    for _ in 0..WAIT_STEPS {
        let control = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is drawn"));
        let step = if control.bottom() > dialog.bottom() {
            px(-40.)
        } else if control.top() < dialog.top() + SETTINGS_HEADER_HEIGHT {
            px(40.)
        } else {
            return;
        };
        visual.simulate_event(ScrollEvent {
            position: rows,
            delta: ScrollDelta::Pixels(point(px(0.), step)),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    }
    panic!("{selector} cannot be scrolled into Settings");
}

/// Whether all of what is named `selector` is drawn below Settings' header and inside the dialog.
pub(crate) fn in_settings_view(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    let dialog = rendered(visual, SETTINGS_SELECTOR).expect("Settings is open");
    let drawn = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is drawn"));
    drawn.top() >= dialog.top() + SETTINGS_HEADER_HEIGHT && drawn.bottom() <= dialog.bottom()
}

/// Clicks the input named `selector` in Settings and replaces its text with `text`, leaving the
/// field focused with the text not yet committed.
///
/// It first makes the window active, as a window being typed into is: an inactive test window
/// sends no blur events, so a control that takes the focus would not commit the field.
pub(crate) fn type_without_leaving(
    visual: &mut VisualTestContext,
    selector: &'static str,
    text: &str,
) {
    activate_window(visual);
    click_in_settings(visual, selector);
    keys(visual, SELECT_ALL_KEYS);
    type_text(visual, text);
}

/// The types of the points in the backup index, newest first.
pub(crate) fn indexed_point_types_newest_first() -> Vec<BackupType> {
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
        .map(|entry| entry.entry_type)
        .collect()
}

/// With one backup point already taken and Data & security on screen, types a rebase ceiling of
/// 0 without leaving the field. A point taken with that ceiling starts a new base, and one taken
/// with the saved ceiling is a diff, so the type of the next point shows which one it used.
pub(crate) fn type_a_rebase_ceiling_of_zero_without_leaving(visual: &mut VisualTestContext) {
    assert_eq!(indexed_point_types_newest_first(), [BackupType::Base]);
    type_without_leaving(
        visual,
        number_selector(NumberSetting::RebaseHardCeiling),
        "0",
    );
    assert_eq!(
        saved_config().backup.rebase_hard_ceiling,
        BackupConfig::default().rebase_hard_ceiling,
        "typing alone saves nothing"
    );
}

pub(crate) fn backup_points_status(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<String> {
    settings_modal(view, visual)
        .read_with(visual, |settings, _| settings.backup_points_status())
        .map(|status| status.to_string())
}

/// What the "Check backups" row shows of its last result, once there is one.
pub(crate) fn verify_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings.result_text(Row::Verify).map(str::to_owned)
    })
}

/// Waits for the check that runs to end and returns what the "Check backups" row shows of it.
pub(crate) fn wait_for_verify_result(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) -> String {
    wait_until(visual, |visual| verify_result(view, visual).is_some());
    verify_result(view, visual).expect("the result is shown")
}

pub(crate) fn operation_progress(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.operation_progress())
}

/// The path of the file of the backup point at `position` in `index.json`.
pub(crate) fn point_file(position: usize) -> PathBuf {
    let backups = adamantine_config::data_dir().join("backups");
    let index = adamantine_backup::index::load_index(&backups.join("index.json"))
        .expect("the backup index reads");
    backups.join(&index.entries[position].filename)
}

/// How long a held read waits for [`HeldFile::release`] before it is let go regardless, long
/// enough for a loaded machine to reach the release.
#[cfg(unix)]
pub(crate) const HOLD_LIMIT: Duration = Duration::from_secs(60);

/// A file swapped for a FIFO, so what reads it waits until [`HeldFile::release`] writes the
/// file's own bytes into it from another thread, and the reader goes on to find the file
/// intact. A read held longer than its limit, as one on the test's own thread would be, since
/// nothing could then release it, is let go and the test fails as the hold drops. A hold still
/// in place when it drops is released then, so a failing test does not leave the reader
/// blocked. The FIFO can be read once: a test holds a file nothing else reads.
#[cfg(unix)]
pub(crate) struct HeldFile {
    path: PathBuf,
    limit: Duration,
    release: std::sync::mpsc::Sender<()>,
    reader_arrived: Arc<AtomicBool>,
    expired: Arc<AtomicBool>,
}

#[cfg(unix)]
impl HeldFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self::with_limit(path, HOLD_LIMIT)
    }

    pub(crate) fn with_limit(path: PathBuf, limit: Duration) -> Self {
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
    pub(crate) fn has_reader(&self) -> bool {
        self.reader_arrived.load(Ordering::SeqCst)
    }

    pub(crate) fn release(&mut self) {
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

pub(crate) const ARCHIVED_PASSKEY: &str = "the passkey before this one";

/// What the Rebuild index row shows of its last result, once there is one.
pub(crate) fn rebuild_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings.result_text(Row::RebuildIndex).map(str::to_owned)
    })
}

pub(crate) fn backup_index_path() -> PathBuf {
    adamantine_config::data_dir()
        .join("backups")
        .join("index.json")
}

pub(crate) fn backup_index_bytes() -> Vec<u8> {
    std::fs::read(backup_index_path()).expect("the backup index reads")
}

pub(crate) fn take_points(count: usize) {
    for _ in 0..count {
        back_up_now(
            &adamantine_config::data_dir(),
            None,
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
}

pub(crate) fn damage_the_newest_point() {
    let backups = adamantine_config::data_dir().join("backups");
    let index =
        adamantine_backup::index::load_index(&backups.join("index.json")).expect("the index reads");
    let newest = index.entries.last().expect("a point is taken");
    std::fs::write(backups.join(&newest.filename), "damaged").expect("the point is damaged");
}

pub(crate) fn listed_point_count(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) -> Option<usize> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings
            .backup_points()
            .and_then(|points| points.as_ref().ok())
            .map(Vec::len)
    })
}

/// Opens the app on `startup` with the saved settings pointing at `api_url`, which is where the
/// chat takes its connection from.
pub(crate) fn open_chatting(
    cx: &mut TestAppContext,
    api_url: &str,
    startup: Startup,
) -> (Entity<AppView>, VisualTestContext) {
    open_chatting_configured(cx, Config::default(), api_url, startup)
}

/// Starts the app with `config` pointed at `api_url`, saved and launched with as `main` does.
pub(crate) fn open_chatting_configured(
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
pub(crate) fn open_chat(
    cx: &mut TestAppContext,
    api_url: &str,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    open_chat_configured(cx, Config::default(), api_url, messages)
}

/// [`open_chat`] launched with `config`.
pub(crate) fn open_chat_configured(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    open_chat_configured_with_rules(cx, config, api_url, messages, &[])
}

/// [`open_chat_configured`] with `rules` stored before the app opens.
pub(crate) fn open_chat_configured_with_rules(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    messages: &[(Role, &str)],
    rules: &[RegexRule],
) -> (Entity<AppView>, VisualTestContext, String) {
    open_chat_prepared(cx, config, api_url, messages, |db| {
        for rule in rules {
            regex_rules::create(db, rule).expect("the rule is stored");
        }
    })
}

/// [`open_chat`] without messages, with `macros` (name, template) stored before the app opens.
pub(crate) fn open_chat_with_macros(
    cx: &mut TestAppContext,
    api_url: &str,
    macros: &[(&str, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    open_chat_prepared(cx, Config::default(), api_url, &[], |db| {
        for (name, template) in macros {
            insert_macro(db, name, template);
        }
    })
}

/// [`open_chat_configured`] with what `prepare` stores before the app opens.
fn open_chat_prepared(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    messages: &[(Role, &str)],
    prepare: impl FnOnce(&Database),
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
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    prepare(&db);
    drop(db);
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, visual) = open_chatting_configured(cx, config, api_url, startup);
    (view, visual, id)
}

pub(crate) fn stored_messages(id: &str) -> Vec<(Role, String)> {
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

pub(crate) fn shown_messages(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<(Role, String)> {
    view.read_with(visual, |view, cx| {
        view.chat()
            .read(cx)
            .messages()
            .iter()
            .map(|message| (message.role, message.text.clone()))
            .collect()
    })
}

pub(crate) fn chat_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&ChatView, &gpui::App) -> T,
) -> T {
    view.read_with(visual, |view, cx| read(view.chat().read(cx), cx))
}

pub(crate) fn draft(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.draft().map(str::to_owned))
}

pub(crate) fn is_generating(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_generating())
}

pub(crate) fn chat_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.error().map(str::to_owned))
}

pub(crate) fn composer_text(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_value(view, visual, |chat, cx| chat.composer_text(cx))
}

pub(crate) fn toggle_sidebar(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    visual.update(|window, cx| view.update(cx, |view, cx| view.toggle_sidebar(window, cx)));
}

pub(crate) fn focus_composer(visual: &mut VisualTestContext) {
    click(visual, COMPOSER_SELECTOR);
}

/// Presses Enter as a Linux or Windows platform delivers it, which is without a character.
/// `simulate_keystrokes("enter")` has GPUI synthesise the character "\n" and, because a
/// composer set to send on Enter lets the key press go on, insert it into the text. No platform
/// does that: macOS routes an unhandled Return to the keybinding path, not to text insertion.
pub(crate) fn press_enter(visual: &mut VisualTestContext) {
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
pub(crate) fn press_shift_enter(visual: &mut VisualTestContext) {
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
pub(crate) fn open_chat_sending_with_shift_enter(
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

pub(crate) fn type_message(visual: &mut VisualTestContext, text: &str) {
    focus_composer(visual);
    visual.simulate_input(text);
    visual.run_until_parked();
}

pub(crate) fn wait_for_draft(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    expected: &str,
) {
    wait_until(visual, |visual| {
        draft(view, visual).as_deref() == Some(expected)
    });
}

/// Waits for the generation to end and for the sessions to be read again after it.
pub(crate) fn wait_for_idle_chat(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| !is_generating(view, visual));
    settle_stored_work(visual);
}

/// Takes the write lock of the data directory's database from another connection, as a second
/// window or an `admc` writing at the same time would. The lock is held until the returned
/// sender is used or dropped; the handle ends once it is released.
pub(crate) fn hold_write_lock() -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    hold_write_lock_then(String::new())
}

/// [`hold_write_lock`], running `sql` while the lock is held, so its writes land just before a
/// write that waited for the lock.
pub(crate) fn hold_write_lock_then(
    sql: String,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    hold_write_lock_of(None, sql)
}

/// The SQL after which the database refuses to store a message that reads `text`.
pub(crate) fn refusing_message(text: &str) -> String {
    format!(
        "CREATE TRIGGER refuse_message BEFORE INSERT ON messages WHEN NEW.content = '{text}'
         BEGIN SELECT RAISE(ABORT, 'injected message failure'); END;"
    )
}

/// [`hold_write_lock_then`] on a database encrypted with `key`.
pub(crate) fn hold_write_lock_of(
    key: Option<DerivedKey>,
    sql: String,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let path = adamantine_config::data_dir().join("data.db");
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let other = Database::open(&path, key.as_ref()).expect("second connection opens");
        other
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the write lock is taken");
        other.execute_batch(&sql).expect("the held write runs");
        held_tx.send(()).expect("the test waits for the lock");
        release_rx.recv().ok();
        other
            .execute_batch("COMMIT")
            .expect("the write lock is released");
    });
    held_rx.recv().expect("the lock holder starts");
    (release_tx, holder)
}

/// Lets go of the write lock and waits until everything that waited for it is shown.
pub(crate) fn store_what_waits(
    (release, holder): (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>),
    visual: &mut VisualTestContext,
) {
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(visual);
}

pub(crate) const CONFIG_HOLD_LIMIT: Duration = Duration::from_secs(10);

/// A change of `config.toml` under way on another thread, which every other write of the file
/// waits for. A foreground that waits for it too is let go after [`CONFIG_HOLD_LIMIT`], so that a
/// test fails instead of hanging.
pub(crate) struct HeldConfigWrite {
    release: std::sync::mpsc::Sender<()>,
    holder: std::thread::JoinHandle<bool>,
}

impl HeldConfigWrite {
    pub(crate) fn new() -> Self {
        let path = adamantine_config::config_path();
        let (held, holding) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _edit = adamantine_config::edit_at(&path).expect("the config loads");
            held.send(()).expect("the test waits for the edit");
            released.recv_timeout(CONFIG_HOLD_LIMIT).is_ok()
        });
        holding.recv().expect("the edit is held");
        Self { release, holder }
    }

    /// Lets the other writes go on. Returns whether they were held until now.
    pub(crate) fn release(self) -> bool {
        self.release.send(()).ok();
        self.holder.join().expect("the edit ends")
    }
}

/// The word the mock tokenizer counts, so that a count says which words a prompt held, however
/// the instruct preset wraps them.
pub(crate) const COUNTED_WORD: &str = "zebra";
pub(crate) const PROBED_CONTEXT_SIZE: usize = 8192;
pub(crate) const COUNT_PAUSE: Duration = Duration::from_millis(500);

/// A server that reports a model, a context of `context_size` tokens, and a tokenizer that finds
/// one token for each [`COUNTED_WORD`] plus `base_tokens`.
pub(crate) fn probed_server(
    runtime: &Runtime,
    context_size: usize,
    base_tokens: usize,
) -> MockServer {
    let server = runtime.block_on(MockServer::start());
    mock_models(runtime, &server, models_response());
    mock_props_and_tokenizer(runtime, &server, context_size, base_tokens);
    server
}

pub(crate) fn mock_props_and_tokenizer(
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

pub(crate) fn counted_words(request: &wiremock::Request, base_tokens: usize) -> ResponseTemplate {
    let body: serde_json::Value = request.body_json().expect("tokenize request is JSON");
    let words = body["content"]
        .as_str()
        .expect("tokenize request has content")
        .matches(COUNTED_WORD)
        .count();
    ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; base_tokens + words] }))
}

/// Lets the pause before a count pass until the context strip reads as `expected` accepts.
pub(crate) fn wait_for_strip(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    expected: impl Fn(&str) -> bool,
) {
    let mut last = String::new();
    for _ in 0..STRIP_WAIT_STEPS {
        visual.executor().advance_clock(COUNT_PAUSE);
        visual.run_until_parked();
        last = context_strip(view, visual).unwrap_or_default();
        if expected(&last) {
            return;
        }
        std::thread::sleep(WAIT_STEP);
    }
    panic!("the context strip still reads {last:?}");
}

pub(crate) const STRIP_WAIT_STEPS: u32 = 400;

/// Lets the pause before a turn prompt preview pass until `pane` shows a prompt that `expected`
/// accepts along with the source it was rendered from.
pub(crate) fn wait_for_turn_prompt_preview(
    visual: &mut VisualTestContext,
    pane: &Entity<TurnPromptPreviewPane>,
    expected: impl Fn(Option<PreviewSourceKind>, &str) -> bool,
) {
    visual.executor().allow_parking();
    let mut last = None;
    for _ in 0..STRIP_WAIT_STEPS {
        visual.executor().advance_clock(COUNT_PAUSE);
        visual.run_until_parked();
        let (source, text) = pane.read_with(visual, |pane, _| (pane.source(), pane.text()));
        if text.as_deref().is_some_and(|text| expected(source, text)) {
            return;
        }
        last = Some((source, text));
        std::thread::sleep(WAIT_STEP);
    }
    panic!("the turn prompt preview still reads {last:?}");
}

pub(crate) fn wait_for_strip_reading(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    expected: &str,
) {
    wait_for_strip(view, visual, |strip| strip == expected);
}

/// Waits for the context size, which the backend probe reports last. Until the probe reports the
/// tokenizer just before it, every file attached is refused and every count is an estimate.
pub(crate) fn wait_for_backend_probe(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        backend(view, visual).context_size.is_some()
    });
}

/// The count a context strip shows, without the context size or the unit. `None` while the
/// strip shows that the prompt is not counted yet.
pub(crate) fn strip_count(strip: &str) -> Option<usize> {
    strip
        .split(' ')
        .next()
        .expect("the strip starts with the count")
        .replace(',', "")
        .parse()
        .ok()
}

pub(crate) const ADA_CARD: &str = r#"{
    "name": "Ada Lovelace",
    "description": "{{char}} is a mathematician who writes to {{user}}.",
    "personality": "Precise",
    "scenario": "",
    "first_mes": "Good day, {{user}}. Shall we compute?",
    "mes_example": ""
}"#;

pub(crate) const BOB_CARD: &str = r#"{
    "name": "Bob Builder",
    "description": "A builder.",
    "personality": "",
    "scenario": "",
    "first_mes": "",
    "mes_example": ""
}"#;

/// Imports a card the way `admc import` does: parsed from card JSON and stored under a new
/// UUID. Returns the id.
pub(crate) fn import_card(db: &Database, json: &str) -> CharacterId {
    let card = adamantine_core::character::parse_card(json)
        .expect("the card parses")
        .card;
    db.insert_character(&card).expect("the card is stored")
}

pub(crate) fn import_persona(db: &Database, name: &str, text: &str) -> PersonaId {
    db.insert_persona(&adamantine_core::persona::PersonaFile {
        name: name.to_owned(),
        persona: text.to_owned(),
    })
    .expect("the persona is stored")
}

/// The id of the live card named `name`, in any case, in the test's data directory.
pub(crate) fn character_id(name: &str) -> CharacterId {
    stored_database()
        .find_character(name)
        .expect("the cards are read")
        .unwrap_or_else(|| panic!("no card is named {name:?}"))
        .0
}

/// The id of the persona named `name`, in any case, in the test's data directory.
pub(crate) fn persona_id(name: &str) -> PersonaId {
    stored_database()
        .find_persona(name)
        .expect("the personas are read")
        .unwrap_or_else(|| panic!("no persona is named {name:?}"))
        .0
}

/// The replacement menu entry for the card named `name`.
pub(crate) fn character_option(name: &str) -> String {
    character_option_selector(character_id(name).uuid())
}

/// The wizard's card for the character named `name`.
pub(crate) fn new_chat_card(name: &str) -> String {
    new_chat_card_selector(&character_id(name))
}

/// The wizard's card for the persona named `name`, or for no persona.
pub(crate) fn new_chat_persona(name: Option<&str>) -> String {
    new_chat_persona_selector(name.map(persona_id).as_ref())
}

/// The Library's card of `kind` for the object named `name`.
pub(crate) fn library_card(kind: Kind, name: &str) -> String {
    let id = match kind {
        Kind::Character => character_id(name).uuid(),
        Kind::Persona => persona_id(name).uuid(),
        other => panic!("the {other:?} Library holds no portrait cards"),
    };
    object_selector(kind, id)
}

/// A plaintext start-up whose database holds the Ada and Bob cards, the persona Charles, and one
/// stored session holding `messages`. Returns the session id.
pub(crate) fn startup_with_roles(messages: &[(Role, &str)]) -> (Startup, String) {
    startup_with_chosen_roles(messages, None, None)
}

/// When each message [`store_cast_session`] stores was sent.
pub(crate) const SENT_AT: &str = "2020-03-04T12:00:00Z";

/// Stores a session of the characters `characters`, with `persona` and the `(role, speaker)`
/// messages, all sent at [`SENT_AT`].
pub(crate) fn store_cast_session(
    characters: &[&str],
    persona: Option<&str>,
    messages: &[(Role, Option<&str>)],
) -> (Startup, String) {
    let (startup, id) = startup_with_roles(&[]);
    let mut db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let mut session = Session {
        characters: characters
            .iter()
            .map(|name| CharacterAttachment::new(character_id(name)))
            .collect(),
        persona: persona.map(persona_id),
        ..Session::default()
    };
    let mut parent = None;
    for (role, speaker) in messages {
        let mut message = adamantine_core::session::Message::new(*role, "Words".to_owned());
        message.timestamp = SENT_AT.to_owned();
        message.speaker = speaker.map(character_id);
        parent = Some(session.tree.push(parent, message));
    }
    db.delete_session(&id)
        .expect("the blank session is deleted");
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    (startup, id)
}

/// [`startup_with_roles`] whose session was created with the character named `character` and
/// the persona named `persona`, as the wizard binds them. A chat keeps them afterwards.
pub(crate) fn startup_with_chosen_roles(
    messages: &[(Role, &str)],
    character: Option<&str>,
    persona: Option<&str>,
) -> (Startup, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let ada = import_card(&db, ADA_CARD);
    let bob = import_card(&db, BOB_CARD);
    let charles = import_persona(&db, "Charles", "An inventor of engines.");
    let mut session = adamantine_core::session::Session {
        characters: character
            .map(|name| match name {
                "Ada Lovelace" => ada,
                "Bob Builder" => bob,
                other => panic!("no card is named {other:?}"),
            })
            .map(CharacterAttachment::new)
            .into_iter()
            .collect(),
        persona: persona.map(|name| match name {
            "Charles" => charles,
            other => panic!("no persona is named {other:?}"),
        }),
        ..adamantine_core::session::Session::default()
    };
    let mut parent = None;
    for (role, text) in messages {
        let message = adamantine_core::session::Message::new(*role, (*text).to_owned());
        parent = Some(session.tree.push(parent, message));
    }
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id)
}

/// [`startup_with_chosen_roles`] bound to Ada Lovelace, whose card was deleted afterwards, so
/// the chat is the one that may take another character. Bob Builder and Charles remain.
pub(crate) fn startup_with_deleted_character(
    messages: &[(Role, &str)],
    persona: Option<&str>,
) -> (Startup, String) {
    let (startup, id) = startup_with_chosen_roles(messages, Some("Ada Lovelace"), persona);
    adamantine_app::characters::delete_character(
        &mut stored_database(),
        &character_id("Ada Lovelace"),
    )
    .expect("the card is deleted");
    (startup, id)
}

pub(crate) fn composer_chips(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<ComposerChips> {
    view.read_with(visual, |view, cx| view.chat().read(cx).chips().clone())
}

pub(crate) fn chips_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&ComposerChips) -> T,
) -> T {
    composer_chips(view, visual).read_with(visual, |chips, _| read(chips))
}

pub(crate) fn replacement_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chips_value(view, visual, ComposerChips::replacement_open)
}

pub(crate) fn chip_label(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    kind: ChipKind,
) -> String {
    chips_value(view, visual, |chips| chips.label(kind).to_string())
}

pub(crate) fn open_menu(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<ChipKind> {
    chips_value(view, visual, ComposerChips::open_menu_kind)
}

pub(crate) fn chip_focused(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    kind: ChipKind,
) -> bool {
    let chips = composer_chips(view, visual);
    visual.update(|window, cx| chips.read(cx).chip_focused(kind, window))
}

pub(crate) fn composer_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).composer_focus(cx).is_focused(window))
}

/// Whether the Library closed after an editor that a chip's menu opened by mouse.
pub(crate) fn back_in_the_composer(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    library_closed(view, visual) && !dialog_open(visual) && composer_focused(view, visual)
}

/// Whether the Library closed after an editor that the menu of the `kind` chip opened by key.
pub(crate) fn back_on_the_chip(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    kind: ChipKind,
) -> bool {
    library_closed(view, visual) && !dialog_open(visual) && chip_focused(view, visual, kind)
}

pub(crate) fn press(visual: &mut VisualTestContext, keystrokes: &str) {
    visual.simulate_keystrokes(keystrokes);
    settle_stored_work(visual);
}

/// [`press`] that leaves the work it starts in flight.
pub(crate) fn press_unsettled(visual: &mut VisualTestContext, keystrokes: &str) {
    visual.simulate_keystrokes(keystrokes);
    visual.run_until_parked();
}

/// [`click`] that leaves the work it starts in flight.
pub(crate) fn click_unsettled(visual: &mut VisualTestContext, selector: &'static str) {
    let place = bounds_of(visual, selector).center();
    visual.simulate_click(place, Modifiers::none());
    visual.run_until_parked();
}

/// Waits for the `config.toml` writes of every window on the GUI's tokio runtime, for a test
/// without a visual context.
pub(crate) fn settle_config_writes(cx: &mut TestAppContext) {
    let busy = |cx: &mut TestAppContext| {
        cx.windows().into_iter().any(|window| {
            cx.update_window(window, |_, window, cx| {
                let root = window.root::<Root>().flatten()?;
                let view = root.read(cx).view().clone().downcast::<AppView>().ok()?;
                Some(view.read(cx).work_busy())
            })
            .is_ok_and(|busy| busy == Some(true))
        })
    };
    cx.executor().allow_parking();
    for _ in 0..WAIT_STEPS {
        cx.run_until_parked();
        if !busy(cx) {
            return;
        }
        std::thread::sleep(WAIT_STEP);
    }
    panic!("the config writes did not settle within {WAIT_STEPS} polls");
}

/// Waits for the reads and writes of every window's queue, `config.toml` writes included. Data
/// operations, probes of the server and what the chat itself runs are left in flight.
pub(crate) fn settle_stored_work(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    // A save asked for on the way out closes the window, so the windows are looked up each time.
    let busy = |visual: &mut VisualTestContext| {
        visual.windows().into_iter().any(|window| {
            visual
                .update_window(window, |_, window, cx| {
                    let root = window.root::<Root>().flatten()?;
                    let view = root.read(cx).view().clone().downcast::<AppView>().ok()?;
                    Some(view.read(cx).work_busy())
                })
                .is_ok_and(|busy| busy == Some(true))
        })
    };
    if busy(visual) {
        wait_until(visual, |visual| !busy(visual));
    }
}

pub(crate) fn chevron_rendered(visual: &mut VisualTestContext, kind: ChipKind, open: bool) -> bool {
    rendered(visual, leak(chip_chevron_selector(kind, open))).is_some()
}

/// The names of the character and persona the stored session `id` is linked to.
pub(crate) fn stored_roles(id: &str) -> (Option<String>, Option<String>) {
    let db = stored_database();
    let session = sessions_store::open_session(&db, id).expect("session opens");
    (
        session
            .character()
            .map(|id| db.load_character_name(id).expect("the name is read")),
        session
            .persona
            .map(|id| db.load_persona(&id).expect("the persona is read").name),
    )
}

/// Opens a menu by clicking `opener` and picks the entry named by `option`.
pub(crate) fn pick(visual: &mut VisualTestContext, opener: &'static str, option: String) {
    click(visual, opener);
    click(visual, leak(option));
}

pub(crate) fn completion_prompts(runtime: &Runtime, server: &MockServer) -> Vec<String> {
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

pub(crate) fn chat_server(runtime: &Runtime) -> MockServer {
    let server = start_mock_backend(runtime);
    mount_completions(
        runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    server
}

pub(crate) fn send_message(view: &Entity<AppView>, visual: &mut VisualTestContext, text: &str) {
    type_message(visual, text);
    press_enter(visual);
    wait_for_idle_chat(view, visual);
}

/// Saves a config that points at `server` and names `default_persona`.
pub(crate) fn save_chat_config(server: &MockServer, default_persona: Option<&PersonaId>) {
    adamantine_config::save(&Config {
        api_url: Some(mock_backend_url(server)),
        default_persona: default_persona.cloned(),
        ..Config::default()
    })
    .expect("config is saved");
}

pub(crate) fn sidebar_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).error().map(str::to_owned)
    })
}

/// Stores text for the persona named `name` that cannot be read as UTF-8, so the persona cannot
/// be loaded while its name can still be listed.
pub(crate) fn corrupt_stored_persona(name: &str) {
    let id = persona_id(name);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE personas SET persona = CAST(x'ff' AS TEXT) WHERE id = ?1",
            [id.to_string()],
        )
        .expect("the persona is corrupted");
}

pub(crate) fn corrupt_stored_card(name: &str) {
    let id = character_id(name);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE characters SET alternate_greetings = 'not json' WHERE id = ?1",
            [id.to_string()],
        )
        .expect("the card is corrupted");
}

/// Clicks Change picture and answers the native file dialog with `choice`.
pub(crate) fn choose_picture(visual: &mut VisualTestContext, choice: Option<&std::path::Path>) {
    click(visual, CHANGE_PICTURE_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    let choice = choice.map(|path| vec![path.to_path_buf()]);
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        choice
    });
    settle_stored_work(visual);
}

/// Gives the card `name` the name `other` behind the app's back, as only a damaged database
/// can: the index that keeps names unique is dropped first.
pub(crate) fn rename_to_a_taken_name(name: &str, other: &str) {
    let db = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    db.execute_batch("DROP INDEX idx_characters_name_key")
        .expect("the index is dropped");
    let renamed = db
        .execute(
            "UPDATE characters SET name = ?1 WHERE name = ?2",
            [other, name],
        )
        .expect("the card is renamed");
    assert_eq!(renamed, 1);
}

/// Serves one streamed reply per completions request, in the order given.
pub(crate) fn mount_replies(runtime: &Runtime, server: &MockServer, replies: &[&str]) {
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

pub(crate) fn branch_labels(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<Option<String>> {
    chat_value(view, visual, |chat, _| {
        chat.messages()
            .iter()
            .map(|message| message.branch_label())
            .collect()
    })
}

pub(crate) fn shown_texts(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    shown_messages(view, visual)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

/// Opens the app on a stored session holding `messages`, with `config` (pointed at `server`) as
/// both the saved and the launch configuration.
pub(crate) fn open_chat_showing(
    cx: &mut TestAppContext,
    server: &MockServer,
    config: Config,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, String) {
    open_chat_showing_with_rules(cx, server, config, messages, &[])
}

/// [`open_chat_showing`] with `rules` stored before the app opens.
pub(crate) fn open_chat_showing_with_rules(
    cx: &mut TestAppContext,
    server: &MockServer,
    config: Config,
    messages: &[(Role, &str)],
    rules: &[RegexRule],
) -> (Entity<AppView>, VisualTestContext, String) {
    let (startup, id) = startup_with_roles(messages);
    store_rules(rules);
    let config = Config {
        api_url: Some(mock_backend_url(server)),
        ..config
    };
    adamantine_config::save(&config).expect("config is saved");
    let (view, visual) = open_visual_app_with_config(cx, config, startup);
    (view, visual, id)
}

pub(crate) fn display_rule(pattern: &str, replacement: &str, target: RuleTarget) -> RegexRule {
    RegexRule {
        name: "test rule".to_owned(),
        pattern: pattern.to_owned(),
        replacement: replacement.to_owned(),
        scopes: BTreeSet::from([Scope::Display]),
        targets: BTreeSet::from([target]),
        enabled: true,
    }
}

/// Stores `rules`, in order, in the database of the data directory, which must exist.
pub(crate) fn store_rules(rules: &[RegexRule]) {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    for rule in rules {
        regex_rules::create(&db, rule).expect("the rule is stored");
    }
}

pub(crate) fn raw_text(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.raw_text(index, cx))
}

pub(crate) fn reasoning_config() -> Config {
    Config {
        reasoning_preset: Some(DEEPSEEK_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    }
}

pub(crate) fn reasoning_open(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> bool {
    chat_value(view, visual, |chat, _| chat.is_reasoning_open(index))
}

pub(crate) const THINKING_REPLY: &str = "<think>\nplan the answer\n</think>\n\nThe **answer**.";

pub(crate) fn chat_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.note().map(str::to_owned))
}

pub(crate) fn send_hint(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_value(view, visual, |chat, cx| chat.send_hint(cx).to_string())
}

pub(crate) fn send_unavailable(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<String> {
    chat_value(view, visual, |chat, cx| {
        chat.send_unavailable_reason(cx)
            .map(|reason| reason.to_string())
    })
}

/// The name and the description of every node of `role` that a screen reader finds now.
pub(crate) fn spoken(visual: &mut VisualTestContext, role: &str) -> Vec<(String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    spoken_nodes(visual, role)
        .iter()
        .map(|aria| (text(&aria["label"]), text(&aria["description"])))
        .collect()
}

/// The accessibility tree of the window as drawn now.
fn accessibility_tree(visual: &mut VisualTestContext) -> Value {
    visual.simulate_accessibility_activation();
    draw_again(visual);
    let tree = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    serde_json::from_str(&tree).expect("the tree is JSON")
}

/// The name of what has the focus, as a screen reader says it.
pub(crate) fn focused_name(visual: &mut VisualTestContext) -> Option<String> {
    let tree = accessibility_tree(visual);
    let focused = tree["gpui_focus"].as_str()?;
    let name = tree["nodes"][focused]["aria"]["label"].as_str()?;
    Some(name.to_owned())
}

/// Presses `key`, such as Tab, until what has the focus has a name that starts with `name`.
pub(crate) fn press_until_focused(visual: &mut VisualTestContext, key: &str, name: &str) {
    const MOST_STOPS: usize = 100;
    let mut passed = Vec::new();
    for _ in 0..MOST_STOPS {
        press(visual, key);
        let focused = focused_name(visual);
        if (focused.as_ref()).is_some_and(|focused| focused.starts_with(name)) {
            return;
        }
        passed.push(focused);
    }
    panic!("{key} does not reach {name}, but {passed:?}");
}

/// All that a screen reader is told of every node of `role` it finds now.
pub(crate) fn spoken_nodes(visual: &mut VisualTestContext, role: &str) -> Vec<Value> {
    let tree = accessibility_tree(visual);
    tree["nodes"]
        .as_object()
        .expect("the tree has nodes")
        .values()
        .map(|node| node["aria"].clone())
        .filter(|aria| aria["role"] == role)
        .collect()
}

/// Types `text` into the focused composer after emptying it.
pub(crate) fn type_anew(visual: &mut VisualTestContext, text: &str) {
    press_unsettled(visual, SELECT_ALL_KEYS);
    press_unsettled(visual, "backspace");
    visual.simulate_input(text);
    visual.run_until_parked();
}

/// Checks that with what the composer holds now Enter only says `reason`, that Send and the hint
/// say the same before the key is pressed, and that the hint is then announced, with no card.
pub(crate) fn assert_refused(view: &Entity<AppView>, visual: &mut VisualTestContext, reason: &str) {
    let typed = composer_text(view, visual);
    assert_eq!(
        send_unavailable(view, visual).as_deref(),
        Some(reason),
        "{typed:?}"
    );
    assert_eq!(send_hint(view, visual), reason, "{typed:?}");
    assert_eq!(chat_note(view, visual), None, "{typed:?}");
    press_enter(visual);
    visual.run_until_parked();
    assert_said_by_the_hint(view, visual, reason);
    assert_eq!(composer_text(view, visual), typed);
}

/// Names the Details button of the failure line.
pub(crate) const CHAT_ERROR_DETAILS_SELECTOR: &str = "chat-error-details";

/// Checks that a refused Enter is told by the hint under the composer, which reads `reason` and is
/// announced, with no card over the composer.
pub(crate) fn assert_said_by_the_hint(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    reason: &str,
) {
    assert_eq!(chat_note(view, visual), None, "{reason}");
    assert_eq!(send_hint(view, visual), reason);
    let alerts = spoken(visual, "Alert");
    assert!(
        alerts.contains(&(reason.to_owned(), String::new())),
        "{reason}: {alerts:?}"
    );
}

pub(crate) fn highlighted_command(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<&'static str> {
    chat_value(view, visual, |chat, _| {
        let row = chat.drawer()?.highlighted()?;
        commands::find(&row.name).map(|command| command.name)
    })
}

pub(crate) const SELECT_ALL_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-a"
} else {
    "ctrl-a"
};

pub(crate) const COPY_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-c"
} else {
    "ctrl-c"
};

/// Empties the composer.
pub(crate) fn select_all_and_clear(visual: &mut VisualTestContext) {
    focus_composer(visual);
    press(visual, SELECT_ALL_KEYS);
    press(visual, "backspace");
}

/// Pastes `text` into the composer and presses Enter.
pub(crate) fn submit(visual: &mut VisualTestContext, text: &str) {
    paste_into_composer(visual, text);
    press_enter(visual);
    settle_stored_work(visual);
}

/// Puts `text` into the focused composer in one step, as a paste does.
pub(crate) fn paste_into_composer(visual: &mut VisualTestContext, text: &str) {
    click_unsettled(visual, COMPOSER_SELECTOR);
    visual.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    visual.simulate_keystrokes(PASTE_KEYS);
    visual.run_until_parked();
}

pub(crate) fn clipboard_text(visual: &mut VisualTestContext) -> Option<String> {
    visual.read_from_clipboard().and_then(|item| item.text())
}

pub(crate) fn paste_into_focus(visual: &mut VisualTestContext, text: &str) {
    visual.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    press(visual, PASTE_KEYS);
}

/// Has the app store a session, for tests that hold that write back under a dialog, where nothing can
/// be typed and sent. Nothing waits in the composer, so the chat says so once the session opens.
pub(crate) fn ask_for_a_session(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    chat.update(visual, |_, cx| cx.emit(ChatViewEvent::StartSession));
    visual.run_until_parked();
}

/// Stores an empty session with the default persona and opens it as its row does, for tests that
/// need a session without a model request.
pub(crate) fn new_blank_chat(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    settle_stored_work(visual);
    let persona = saved_config().default_persona;
    let id = view.read_with(visual, |view, _| {
        let db_key = view.keys().map(|keys| keys.db_key());
        let mut db = Database::open(&adamantine_config::data_dir().join("data.db"), db_key)
            .expect("the database opens");
        sessions_store::create_session_with(&mut db, persona.as_ref())
            .expect("the session is stored")
    });
    let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
    sidebar.update(visual, |_, cx| cx.emit(SidebarEvent::Open(id)));
    settle_stored_work(visual);
}

pub(crate) const PASTE_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-v"
} else {
    "ctrl-v"
};

/// Presses and releases Enter on the focused element, as a click on a button needs both.
pub(crate) fn activate_focused(visual: &mut VisualTestContext) {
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

pub(crate) const NEW_PASSKEY: &str = "an entirely different passkey";

/// Types `typed` on the unlock screen and submits it, once an automatic unlock still under way
/// (a remembered device, askpass) has given the screen back, since the screen ignores a submit
/// while it is busy.
pub(crate) fn unlock_with_typed_passkey(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    typed: &str,
) {
    wait_until(visual, |visual| is_idle(view, visual));
    visual.simulate_input(typed);
    visual.simulate_keystrokes("enter");
    wait_until(visual, |visual| is_idle(view, visual));
    settle_stored_work(visual);
}

pub(crate) fn type_into_focus(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_input(text);
    visual.run_until_parked();
}

pub(crate) fn drawer_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.drawer().is_some())
}

/// The rows of the open drawer as assistive technology hears them, and which one is highlighted.
pub(crate) fn drawer_options(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<(String, bool)> {
    chat_value(view, visual, |chat, _| {
        let drawer = chat.drawer().expect("the drawer is open");
        let rows = drawer.rows().iter().enumerate();
        rows.map(|(index, row)| (row.label(), index == drawer.selected))
            .collect()
    })
}

/// The rows the drawer lists under `heading`, as (name, detail), in the order shown. Empty while it
/// is closed or lists something else.
pub(crate) fn drawer_rows(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    heading: &str,
) -> Vec<(String, String)> {
    chat_value(view, visual, |chat, _| {
        let drawer = chat.drawer().filter(|drawer| drawer.heading == heading);
        let rows = drawer.map(|drawer| drawer.rows()).unwrap_or_default();
        rows.iter()
            .map(|row| (row.name.clone(), row.detail.clone()))
            .collect()
    })
}

pub(crate) fn drawer_commands(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<&'static str> {
    drawer_rows(view, visual, "Commands")
        .iter()
        .map(|(name, _)| commands::find(name).expect("a command is listed").name)
        .collect()
}

/// The Macros the drawer lists as (name, first line of the template), in the order shown. Empty
/// while it offers a new one.
pub(crate) fn drawer_macros(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<(String, String)> {
    drawer_rows(view, visual, "Macros")
        .into_iter()
        .filter(|(name, _)| name != NEW_MACRO_LABEL)
        .collect()
}

pub(crate) fn open_drawer_with_keys(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.run_until_parked();
    assert!(drawer_open(view, visual), "the shortcut opens the drawer");
}

pub(crate) fn assert_drawer_stays_closed(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.run_until_parked();
    assert!(!drawer_open(view, visual));
    assert_eq!(rendered(visual, DRAWER_SELECTOR), None);
}

/// The Tab stops of a stored reply's action pill, Retry, Copy, Edit, Fork and Raw, which come
/// before any control in the text under it.
pub(crate) const REPLY_ACTION_STOPS: usize = 5;

/// Presses Tab `count` times.
pub(crate) fn tab(visual: &mut VisualTestContext, count: usize) {
    keys(visual, &"tab ".repeat(count));
}

/// Moves the keyboard focus to message `index`, counting from the top of the list.
pub(crate) fn focus_message(visual: &mut VisualTestContext, index: usize) {
    keys(visual, PANE_FOCUS_KEYS[1]);
    keys(visual, &"down ".repeat(index + 1));
}

pub(crate) const FOUR_MESSAGES: [(Role, &str); 4] = [
    (Role::User, "Question"),
    (Role::Assistant, "Answer"),
    (Role::User, "More"),
    (Role::Assistant, "Even more"),
];

/// The laid out parts of the header of row `index`: the portrait, the name and the timestamp.
pub(crate) fn header_bounds(visual: &mut VisualTestContext, index: usize) -> [Bounds<Pixels>; 3] {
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

/// Layout lands on device pixels, so a length the frame gives is met to within one.
#[track_caller]
pub(crate) fn assert_near(actual: Pixels, expected: f32, what: &str) {
    assert!(
        (actual - px(expected)).abs() <= px(1.),
        "{what}: {actual:?}, expected {expected}px"
    );
}

/// The text of message row `index` as laid out: its body without the focus outline that the
/// rendered markdown reserves around it.
pub(crate) fn body_text_bounds(visual: &mut VisualTestContext, index: usize) -> Bounds<Pixels> {
    bounds_of(visual, leak(body_selector(index))).dilate(px(-2.))
}

/// The rows, among the first `count`, whose action pill is visible.
pub(crate) fn rows_showing_actions(visual: &mut VisualTestContext, count: usize) -> Vec<usize> {
    (0..count)
        .filter(|&index| rendered(visual, leak(shown_actions_selector(index))).is_some())
        .collect()
}

/// Scrolls the message list up by `delta_y`, or down by a negative one.
pub(crate) fn wheel(visual: &mut VisualTestContext, delta_y: f32) {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    visual.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))),
        ..ScrollEvent::default()
    });
    draw_again(visual);
}

pub(crate) fn hover(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"));
    visual.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    visual.run_until_parked();
}

pub(crate) fn menu_is_open(visual: &mut VisualTestContext) -> bool {
    rendered(visual, ROW_MENU_SELECTOR).is_some()
}

/// Chooses the entry `downs` presses of Down into the open menu, which pass over the entries
/// that are disabled and wrap around at the end.
pub(crate) fn choose_from_menu(visual: &mut VisualTestContext, downs: usize) {
    assert!(menu_is_open(visual), "no menu is open");
    for _ in 0..downs {
        keys(visual, "down");
    }
    keys(visual, "enter");
}

pub(crate) fn right_click_at(visual: &mut VisualTestContext, position: gpui::Point<Pixels>) {
    visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    visual.run_until_parked();
}

/// Makes the window the active one, which GPUI needs before it reports focus changes to
/// listeners. The drawer and the row menu both close through such a listener.
pub(crate) fn activate_window(visual: &mut VisualTestContext) {
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
}

pub(crate) const WIDE_WINDOW: f32 = 1200.;
pub(crate) const NARROW_WINDOW: f32 = 780.;
pub(crate) const ADA_NAME: &str = "Ada Lovelace";
pub(crate) const BOB_NAME: &str = "Bob Builder";
pub(crate) const CHARLES_NAME: &str = "Charles";
pub(crate) const ADA_PICTURE: &[u8] = include_bytes!("../../../cli/tests/fixtures/ada-card.png");

/// How many polls of [`WAIT_STEP`] a picture chosen for a closed draft is given to show up.
pub(crate) const STALE_PICTURE_POLLS: u32 = 200;

pub(crate) const ANNOTATED_ADA_CARD: &str = r#"{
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
pub(crate) fn library_startup() -> (Startup, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let ada = import_card(&db, ANNOTATED_ADA_CARD);
    import_card(&db, BOB_CARD);
    let charles = import_persona(&db, "Charles", "An inventor of engines.");
    let id = sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &ada,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .expect("a session is created");
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &ada,
            persona: Some(&charles),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .expect("a session is created");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id)
}

pub(crate) fn library(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<Library> {
    view.read_with(visual, |view, _| view.library().cloned())
        .expect("the Library is open")
}

/// Saves the open editor's draft by keyboard.
pub(crate) fn save(visual: &mut VisualTestContext) {
    press(visual, SAVE_DRAFT_KEYS);
}

/// The Library reads on the GUI's tokio runtime as soon as it opens, and a read can finish
/// before the test first waits for it. The test executor accepts that wake only if parking was
/// already allowed, so call this before anything that opens the Library.
pub(crate) fn allow_library_reads(visual: &VisualTestContext) {
    visual.executor().allow_parking();
}

/// Opens the Library in a window `width` wide and waits for it to load.
pub(crate) fn open_library(
    cx: &mut TestAppContext,
    startup: Startup,
    width: f32,
) -> (WindowHandle<Root>, Entity<AppView>, VisualTestContext) {
    let (window, view) = open_app_with(cx, Config::default(), startup);
    cx.simulate_window_resize(window.into(), size(px(width), px(720.)));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    allow_library_reads(&visual);
    press_library_button(&mut visual);
    settle_stored_work(&mut visual);
    (window, view, visual)
}

pub(crate) fn card_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.card_labels())
}

pub(crate) fn keys(visual: &mut VisualTestContext, keystrokes: &str) {
    press(visual, keystrokes);
}

pub(crate) fn type_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_input(text);
    visual.run_until_parked();
}

pub(crate) fn primary_enter() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

/// Narrows Settings to the rows whose title contains `query`.
pub(crate) fn find_setting(visual: &mut VisualTestContext, query: &str) {
    keys(visual, filter_shortcut());
    keys(visual, SELECT_ALL_KEYS);
    type_text(visual, query);
}

pub(crate) fn filter_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    }
}

/// How many different places Tab visits before it comes round again. A control that can be
/// used, added anywhere, is one more of them; a switched-off one is not counted.
pub(crate) fn tab_stop_count(visual: &mut VisualTestContext) -> usize {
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

/// The background of the quad painted exactly over `area` in the last frame.
pub(crate) fn fill_of(visual: &mut VisualTestContext, area: Bounds<Pixels>) -> Option<Background> {
    visual.update(|window, _| {
        let area = area.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == area)
            .map(|quad| quad.background)
    })
}

/// Whether a portrait in `selector` is filled in, as initials are, in the frame drawn last:
/// neither the empty tile nor a picture paints a 2:3 fill.
pub(crate) fn shows_initials(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    let area = bounds_of(visual, selector);
    visual.update(|window, _| {
        let area = area.scale(window.scale_factor());
        window.painted_quads().into_iter().any(|quad| {
            let size = quad.bounds.size;
            area.union(&quad.bounds) == area
                && size.height.as_f32() == size.width.as_f32() * 1.5
                && !quad.background.is_transparent()
        })
    })
}

/// Stores a sampling preset with the built-in parameters and this temperature.
pub(crate) fn store_preset(db: &Database, name: &str, temperature: f64) -> Uuid {
    let params = SamplingParams {
        temperature,
        ..SamplingParams::default()
    };
    sampling_presets::create(db, name, &params).expect("the preset is stored")
}

/// A plaintext start-up with one stored session and a preset "Creative" at temperature 1.3.
pub(crate) fn startup_with_preset() -> (Startup, String, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let creative = store_preset(&db, "Creative", 1.3);
    let session = adamantine_core::session::Session::default();
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id, creative)
}

/// A start-up over a plaintext database that `prepare` has changed first.
pub(crate) fn startup_after(prepare: impl FnOnce(&mut Database)) -> Startup {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    prepare(&mut db);
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

/// Stores a Macro where the running app does not look again: the composer's drawer lists only what
/// was stored before the app opened or through it.
pub(crate) fn store_macro(name: &str, template: &str) {
    insert_macro(&stored_database(), name, template);
}

pub(crate) fn insert_macro(db: &Database, name: &str, template: &str) {
    db.insert_macro(&Macro {
        name: name.to_owned(),
        template: template.to_owned(),
    })
    .expect("the macro is stored");
}

pub(crate) fn stored_database() -> Database {
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
}

pub(crate) fn linked_preset(session_id: &str) -> Uuid {
    stored_database()
        .session_sampling_preset(session_id)
        .expect("the session has a preset")
        .id
}

pub(crate) fn completion_temperatures(runtime: &Runtime, server: &MockServer) -> Vec<f64> {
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

pub(crate) fn sampling_option(id: Uuid) -> &'static str {
    leak(sampling_option_selector(id))
}

pub(crate) fn show_presets(visual: &mut VisualTestContext) {
    click(visual, leak(rail_selector(Kind::SamplingPreset)));
}

pub(crate) fn set_parameter(visual: &mut VisualTestContext, parameter: Parameter, text: &str) {
    type_into(visual, parameter_selector(parameter), text);
}

/// The selector of the button for `act` in the footer of the details of an object of `kind`.
pub(crate) fn action(kind: Kind, act: Act) -> &'static str {
    leak(action_selector(kind, act))
}

pub(crate) fn row_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, cx| library.row_labels(cx))
}

pub(crate) fn selected_row(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, _| library.selected_row())
}

pub(crate) fn menu_row(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, cx| library.menu_row(cx))
}

pub(crate) fn list_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| library.note().map(ToString::to_string))
}

pub(crate) fn rename_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| {
        library.rename_error().map(str::to_owned)
    })
}

pub(crate) fn preset_row(id: Uuid) -> &'static str {
    leak(object_selector(Kind::SamplingPreset, id))
}

pub(crate) fn editor_breadcrumb(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<String> {
    library(view, visual).read_with(visual, |library, cx| library.breadcrumb(cx))
}

fn of_draft<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&DraftHead, &App) -> T,
) -> T {
    library(view, visual).read_with(visual, |library, cx| {
        read(library.draft_head(cx).expect("an editor is open"), cx)
    })
}

/// What the Name field of the open editor holds.
pub(crate) fn editor_name(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    of_draft(view, visual, DraftHead::name)
}

/// Why the open editor says its name was refused.
pub(crate) fn name_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    of_draft(view, visual, |head, _| head.name_error().map(str::to_owned))
}

/// Why the open editor says its draft was refused for another reason than the name.
pub(crate) fn editor_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    of_draft(view, visual, |head, _| head.error().map(str::to_owned))
}

/// What a Library that had its dialog showed each time it changed since [`watch_library`]: its
/// section and whether `editor_open` held. The Library is not drawn in between, so each of these
/// is a state a frame could have painted.
pub(crate) struct LibraryStates(Rc<RefCell<Vec<(Kind, bool)>>>);

impl LibraryStates {
    pub(crate) fn seen(&self) -> Vec<(Kind, bool)> {
        self.0.borrow().clone()
    }
}

/// Records every change of every Library opened from now on, while it has its dialog. The test
/// executor draws between its own steps at times of its choosing, so the states are watched
/// where they change instead of where they are painted.
pub(crate) fn watch_library(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    editor_open: fn(&Library) -> bool,
) -> LibraryStates {
    let states = Rc::new(RefCell::new(Vec::new()));
    let (view, recorded) = (view.downgrade(), states.clone());
    visual.update(|_, cx| {
        cx.observe_new(move |_: &mut Library, _, cx: &mut Context<Library>| {
            let (view, recorded) = (view.clone(), recorded.clone());
            cx.observe(&cx.entity(), move |library, _, cx| {
                if view
                    .read_with(&*cx, |view, _| view.library().is_some())
                    .is_ok_and(|shown| shown)
                {
                    recorded
                        .borrow_mut()
                        .push((library.kind(), editor_open(library)));
                }
            })
            .detach();
        })
        .detach();
    });
    LibraryStates(states)
}

pub(crate) fn library_closed(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.library().is_none())
}

pub(crate) fn guard_open(visual: &mut VisualTestContext) -> bool {
    rendered(visual, UNSAVED_CANCEL_SELECTOR).is_some()
}

pub(crate) fn stored_preset(id: Uuid) -> adamantine_core::sampling::SamplingPreset {
    stored_database()
        .get_sampling_preset(id)
        .expect("the preset is stored")
}

pub(crate) fn stored_preset_names() -> Vec<String> {
    stored_database()
        .list_sampling_presets()
        .expect("presets are listed")
        .into_iter()
        .map(|preset| preset.name)
        .collect()
}

/// Opens the editor on "Creative" from the list.
pub(crate) fn edit_from_list(visual: &mut VisualTestContext, id: Uuid) {
    click(visual, preset_row(id));
    press(visual, "enter");
}

pub(crate) fn right_click(visual: &mut VisualTestContext, selector: &'static str) {
    let position = rendered(visual, selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"))
        .center();
    visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    visual.run_until_parked();
}

pub(crate) fn wizard(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<NewChatWizard> {
    view.read_with(visual, |view, _| view.new_chat_wizard().cloned())
        .expect("the new-chat wizard is open")
}

pub(crate) fn wizard_is_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.new_chat_wizard().is_some())
}

pub(crate) fn wizard_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&NewChatWizard, &App) -> T,
) -> T {
    wizard(view, visual).read_with(visual, read)
}

/// Opens the wizard from the start screen.
pub(crate) fn open_wizard(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    // GPUI tells focus listeners nothing while a window is inactive.
    activate_window(visual);
    allow_library_reads(visual);
    if open_id(view, visual).is_some() {
        press_new_chat_button(visual);
    }
    click(visual, START_CHARACTER_SELECTOR);
    wait_until(visual, |visual| wizard_is_open(view, visual));
}

/// Starts a chat with the character named `name` through the wizard, keeping what it
/// preselects.
pub(crate) fn new_chat_with(view: &Entity<AppView>, visual: &mut VisualTestContext, name: &str) {
    open_wizard(view, visual);
    click(visual, leak(new_chat_card(name)));
    for _ in 0..3 {
        keys(visual, primary_enter());
    }
    assert!(!wizard_is_open(view, visual), "the wizard finished");
}

pub(crate) fn context_strip(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.context_strip())
}

pub(crate) fn action_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).action_focused(window))
}

/// Tabs from the composer past the Attach button and the last chip, the Prompt chip, to whatever
/// takes the focus after it. A chip that only shows its choice is no stop.
pub(crate) fn tab_past_the_chips(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    focus_composer(visual);
    for _ in 0..6 {
        press(visual, "tab");
        if chip_focused(view, visual, ChipKind::Prompt) {
            press(visual, "tab");
            return;
        }
    }
    panic!("Tab did not reach the prompt chip");
}

pub(crate) const DROPPED_CARD: &str =
    r#"{"name": "Grace Hopper", "description": "An admiral.\nOf the navy.", "first_mes": "Hi."}"#;

/// Writes `files` (name, contents) to a directory of their own and returns their paths in order.
pub(crate) fn files_to_import(files: &[(&str, &str)]) -> (TempDir, Vec<PathBuf>) {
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
pub(crate) fn drag_files_over(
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

/// Drops the files dragged over `position`, runs none of the tasks the drop starts and draws the
/// frame it led to, so that nothing read from the files is shown yet.
pub(crate) fn drop_without_running_tasks(
    visual: &mut VisualTestContext,
    position: gpui::Point<Pixels>,
) {
    visual.update(|window, cx| {
        window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    });
    visual.update(|window, cx| window.draw(cx).clear(cx));
}

/// Drags `paths` over `position` and drops them there.
pub(crate) fn drop_files(
    visual: &mut VisualTestContext,
    position: gpui::Point<Pixels>,
    paths: &[PathBuf],
) {
    drag_files_over(visual, position, paths);
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(visual);
}

pub(crate) fn import_view(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<Entity<ImportView>> {
    view.read_with(visual, |view, cx| {
        view.library()?.read(cx).import_view().cloned()
    })
}

/// Waits for the Import view to read its files and returns its rows.
pub(crate) fn import_rows(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) -> Vec<ImportRow> {
    wait_until(visual, |visual| {
        import_view(view, visual)
            .is_some_and(|import| import.read_with(visual, |import, _| !import.is_reading()))
    });
    import_view(view, visual)
        .expect("the Import view is open")
        .read_with(visual, |import, _| import.rows())
}

pub(crate) fn somewhere_in_the_window(visual: &mut VisualTestContext) -> gpui::Point<Pixels> {
    rendered(visual, SIDEBAR_SELECTOR)
        .expect("the sidebar is shown")
        .center()
}

/// Clicks Import… and answers the file dialog with `paths`.
pub(crate) fn import_through_the_dialog(visual: &mut VisualTestContext, paths: &[PathBuf]) {
    click(visual, adamantine_gui::library::IMPORT_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    let paths = paths.to_vec();
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && options.multiple);
        Some(paths)
    });
    settle_stored_work(visual);
}

/// Clicks "Import N" and waits for the commit to end.
pub(crate) fn commit_import(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let import = import_view(view, visual).expect("the Import view is open");
    click(visual, IMPORT_COMMIT_SELECTOR);
    wait_for_commit_end(&import, visual);
}

/// Waits until `import` shows its commit as ended and what the commit changed is read again. The
/// data operation ends on a worker thread before the view hears of it.
pub(crate) fn wait_for_commit_end(import: &Entity<ImportView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        !import.read_with(visual, |import, _| import.is_committing())
    });
    settle_stored_work(visual);
}

pub(crate) fn import_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    import_view(view, visual)
        .expect("the Import view is open")
        .read_with(visual, |import, _| import.status())
}

/// Chooses Replace for the `item`th item of the `file`th file and waits for its confirmation,
/// which opens once the sessions that use the stored item are counted off the foreground.
pub(crate) fn choose_replace(visual: &mut VisualTestContext, file: usize, item: usize) {
    pick(
        visual,
        leak(collision_select_selector(file, item)),
        collision_option_selector(file, item, CollisionChoice::Replace),
    );
    wait_until(visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
}

pub(crate) fn input_blocked(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.input_blocked())
}

/// Waits until a restore or a replace has run and the window takes input again. A replace begins
/// only once the writes asked for before it are over, so those are waited for first.
pub(crate) fn wait_for_restore(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    settle_stored_work(visual);
    wait_until(visual, |visual| {
        !input_blocked(view, visual)
            && view
                .read_with(visual, |view, _| view.data_operations().running())
                .is_none()
    });
    settle_stored_work(visual);
}

/// Makes the stored default instruct preset unreadable, and the presets with it.
pub(crate) fn corrupt_the_default_instruct_preset() {
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE instruct_presets SET input_sequence = CAST(x'ff' AS TEXT) WHERE id = ?1",
            [adamantine_core::preset::DEFAULT_INSTRUCT_PRESET_ID.to_string()],
        )
        .expect("the preset is corrupted");
}

/// Why the last change of the setting of `row` was refused.
pub(crate) fn refusal(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    row: Row,
) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |s, _| s.refusal(row).map(str::to_owned))
}

/// What the backup points' heading says of the last restore.
pub(crate) fn restore_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings.result_text(Row::BackupPoints).map(str::to_owned)
    })
}

/// What the "Replace database" row says of the last replacement.
pub(crate) fn replace_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings
            .result_text(Row::ReplaceDatabase)
            .map(str::to_owned)
    })
}

pub(crate) fn settings_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.error())
}

/// Room left under a row scrolled into view. The page's end leaves no more than its bottom
/// padding under the last one.
const SETTINGS_BOTTOM_MARGIN: f32 = 4.;

/// Waits until the open Settings lists `count` backup points, then scrolls Settings until the
/// last of them is in view, so a click reaches every row.
pub(crate) fn show_listed_points(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    count: usize,
) {
    wait_until(visual, |visual| {
        listed_point_count(view, visual) == Some(count)
    });
    let last = settings_modal(view, visual).read_with(visual, |settings, _| {
        let points = settings
            .backup_points()
            .expect("read")
            .as_ref()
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
        visual.simulate_event(ScrollEvent {
            position: point(shown.right() - px(40.), shown.center().y),
            delta: ScrollDelta::Pixels(point(px(0.), -overflow)),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    }
    panic!("Settings never scrolled the backup points into view");
}

/// Writes a plaintext database copy, as Export database or `admc db dump` writes it, holding
/// one session with `id` named `name`. Returns the directory that holds it and its path.
pub(crate) fn plaintext_copy_with_session(id: &str, name: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("copy.db");
    let mut copy = Database::open(&path, None).expect("the copy is created");
    copy.insert_session(id, &adamantine_core::session::Session::default(), None)
        .expect("session is stored");
    sessions_store::rename_session(&copy, id, name).expect("session is renamed");
    (dir, path)
}

/// Clicks Replace database's button and answers the file dialog with `path`.
pub(crate) fn choose_replacement_file(visual: &mut VisualTestContext, path: &Path) {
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
pub(crate) fn ask_to_replace_with(visual: &mut VisualTestContext, path: &Path) {
    choose_replacement_file(visual, path);
    wait_until(visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
}

/// Writes `files` (name, contents) to a directory of their own and returns their paths in order.
pub(crate) fn files_on_disk(files: &[(&str, &str)]) -> (TempDir, Vec<PathBuf>) {
    let dir = TempDir::new().expect("a directory for the files");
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

pub(crate) fn thumbnails(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chat_value(view, visual, |chat, _| chat.thumbnails())
}

/// Whether the composer's thumbnail `index` has the focus.
pub(crate) fn thumbnail_focused(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    index: usize,
) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).thumbnail_focused(index, window))
}

/// What every tokenize request counts besides the words, so a count by the server tokenizer can
/// never be mistaken for the character estimate.
pub(crate) const BASE_TOKENS: usize = 7;

/// Opens a chat on a server whose tokenizer answers, and waits until the chat counts with it.
pub(crate) fn open_counting_chat(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    messages: &[(Role, &str)],
) -> (
    Entity<AppView>,
    VisualTestContext,
    String,
    wiremock::MockServer,
) {
    let server = probed_server(runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(runtime, &server, &["Read it."]);
    cx.executor().allow_parking();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), messages);
    wait_for_strip(&view, &mut visual, |strip| {
        strip == format!("{BASE_TOKENS} / 8,192 tokens")
    });
    (view, visual, id, server)
}

/// Opens the dialog with the Attach button and chooses `paths` in it.
pub(crate) fn attach(visual: &mut VisualTestContext, paths: &[PathBuf]) {
    click(visual, ATTACH_SELECTOR);
    let paths = paths.to_vec();
    visual.simulate_path_prompt_response(move |_| Some(paths));
}

// Condensing set-up shared by the condensing and settings modules.

pub(crate) const SUMMARY: &str = "They greeted each other and talked at length.";

/// About 240 estimated tokens: two of them stay under the trigger of [`condensing`], three cross
/// it.
pub(crate) fn long(word: &str) -> String {
    format!("{word} ").repeat(160)
}

/// Condensing at 30% of a 2048-token context, keeping the last two units.
pub(crate) fn condensing() -> Config {
    Config {
        summarization: SummarizationConfig {
            context_size: 2048,
            trigger_percent: 30,
            keep_last: 2,
            ..SummarizationConfig::default()
        },
        ..Config::default()
    }
}

/// [`condensing`] with its summary requests sent to `held`.
pub(crate) fn condensing_at(held: &HeldSummaries) -> Config {
    let mut config = condensing();
    config.summarization.api_url = Some(held.api_url.clone());
    config
}

/// A backend that streams `reply` to every chat request and has no summary endpoint yet.
pub(crate) fn streaming_backend(runtime: &Runtime, reply: &str) -> MockServer {
    let server = start_mock_backend(runtime);
    stream_replies(runtime, &server, reply);
    server
}

/// Streams `reply` to every chat request `server` receives.
pub(crate) fn stream_replies(runtime: &Runtime, server: &MockServer, reply: &str) {
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(body_partial_json(json!({ "stream": true })))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&[reply])))
            .mount(server),
    );
}

/// Answers summary requests with `response`, at most `times` times when given.
pub(crate) fn summaries(
    runtime: &Runtime,
    server: &MockServer,
    response: ResponseTemplate,
    times: Option<u64>,
) {
    let mock = Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .and(body_partial_json(json!({ "stream": false })))
        .respond_with(response);
    let mock = match times {
        Some(times) => mock.up_to_n_times(times),
        None => mock,
    };
    runtime.block_on(mock.mount(server));
}

/// The line a file summary request opens with, before the file's text.
pub(crate) const FILE_REQUEST_START: &str = "--- FILE ---";

/// The prompts of the conversation summary requests the server received, oldest first.
pub(crate) fn conversation_prompts(runtime: &Runtime, server: &MockServer) -> Vec<String> {
    prompts(runtime, server, false)
        .into_iter()
        .filter(|prompt| !prompt.starts_with(FILE_REQUEST_START))
        .collect()
}

pub(crate) fn summary_reply() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "choices": [{ "text": SUMMARY }] }))
}

/// The prompts of the requests the server received that ask for `stream`ed text, oldest first.
pub(crate) fn prompts(runtime: &Runtime, server: &MockServer, stream: bool) -> Vec<String> {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .filter_map(|request| {
            let body: Value = request.body_json().expect("the request is JSON");
            (body["stream"].as_bool() == Some(stream))
                .then(|| body["prompt"].as_str().expect("a prompt").to_owned())
        })
        .collect()
}

pub(crate) fn stored_session(id: &str) -> Session {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    sessions_store::open_session(&db, id).expect("session opens")
}

/// The stored Summary nodes with their parent and children.
pub(crate) fn stored_summaries(id: &str) -> Vec<(String, Option<usize>, Vec<usize>)> {
    stored_session(id)
        .tree
        .nodes()
        .iter()
        .filter(|node| node.message.role == Role::Summary)
        .map(|node| {
            (
                node.message.content.clone(),
                node.parent,
                node.children.clone(),
            )
        })
        .collect()
}

pub(crate) fn send(visual: &mut VisualTestContext, text: &str) {
    type_message(visual, text);
    press_enter(visual);
}

// The attachment viewer and the summary state it shows.

/// The attachment the open viewer shows, if one is open.
pub(crate) fn viewed(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<ViewedAttachment> {
    chat_value(view, visual, |chat, cx| chat.viewed_attachment(cx))
}

pub(crate) const SUMMARIZE_NOW: &str = "Summarize now";
pub(crate) const REGENERATE: &str = "Regenerate";
pub(crate) const SUMMARIZING: &str = "Summarizing\u{2026}";
pub(crate) const STORED_TEXT: &str = "zebra zebra";
pub(crate) const FIRST_SUMMARY: &str = "The notes are about zebras.";

pub(crate) fn open_stored_viewer(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    focus_message(visual, 0);
    press(visual, "tab");
    activate_focused(visual);
    assert!(viewed(view, visual).is_some(), "the chip opens the viewer");
}

/// What the open viewer says of the file summary, and its action.
pub(crate) fn summary_shown(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> (Option<String>, Option<&'static str>) {
    viewed(view, visual)
        .map(|viewed| (viewed.summary, viewed.summary_action))
        .expect("the viewer is open")
}

pub(crate) fn wait_for_summary(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    wanted: &str,
) {
    wait_until(visual, |visual| {
        summary_shown(view, visual).0.as_deref() == Some(wanted)
    });
}

/// Waits for a file with no summary yet: the action and nothing to read beside it.
pub(crate) fn wait_for_summarize_offer(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        summary_shown(view, visual) == (None, Some(SUMMARIZE_NOW))
    });
}

/// Stores `summary` as that of [`STORED_TEXT`] in session `id`.
pub(crate) fn seed_file_summary(id: &str, summary: &FileSummary) {
    let hash = content_hash_hex(STORED_TEXT.as_bytes());
    stored_database()
        .store_file_summary(id, &hash, "notes.md", summary)
        .expect("the summary is stored");
}

/// The stored summary of the file whose text is `text` in session `id`.
pub(crate) fn stored_file_summary(id: &str, text: &str) -> Option<FileSummary> {
    stored_database()
        .file_summary(id, &content_hash_hex(text.as_bytes()))
        .expect("file summaries are read")
}

pub(crate) fn done(summary: &str) -> FileSummary {
    FileSummary::Done(summary.to_owned())
}

/// Answers file summary requests with `response`, at most `times` times when given, ahead of
/// other non-streamed completions.
pub(crate) fn file_summaries(
    runtime: &Runtime,
    server: &MockServer,
    response: ResponseTemplate,
    times: Option<u64>,
) {
    let mock = Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .and(body_partial_json(json!({ "stream": false })))
        .and(body_string_contains(FILE_REQUEST_START))
        .respond_with(response)
        .with_priority(1);
    let mock = match times {
        Some(times) => mock.up_to_n_times(times),
        None => mock,
    };
    runtime.block_on(mock.mount(server));
}

pub(crate) fn file_summary_reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "choices": [{ "text": text }] }))
}

/// Why the last Regenerate failed, as the open viewer says it.
pub(crate) fn summary_failure(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<String> {
    viewed(view, visual).and_then(|viewed| viewed.summary_failure)
}

/// A way out of an open editor.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Route {
    Cancel,
    Escape,
    CloseButton,
}

/// Leaves the open editor by `route`, where Cancel is the button named `cancel`.
pub(crate) fn take_route(visual: &mut VisualTestContext, route: Route, cancel: &'static str) {
    match route {
        Route::Cancel => click(visual, cancel),
        Route::Escape => press(visual, "escape"),
        Route::CloseButton => click(visual, adamantine_gui::library::CLOSE_SELECTOR),
    }
}

/// Where the save dialog is answered: a new directory and the file name it chose.
pub(crate) fn exported_path(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().join(name)
}

/// Fails the file dialog that is open as one that cannot open does. The test platform answers a
/// path prompt only with a choice, so the answer is dropped unanswered, as a panic inside the
/// response does.
pub(crate) fn fail_path_prompt(visual: &mut VisualTestContext) {
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        visual.simulate_path_prompt_response(|_| panic!("the platform dialog fails"));
    }));
    assert!(dropped.is_err());
}

/// Fails the save dialog that is open, as [`fail_path_prompt`] fails an open dialog.
pub(crate) fn fail_save_prompt(visual: &mut VisualTestContext) {
    assert!(visual.did_prompt_for_new_path(), "the save dialog opens");
    let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        visual.simulate_new_path_selection(|_| panic!("the platform dialog fails"));
    }));
    assert!(dropped.is_err());
}

/// Answers the save dialog the Export… button opened with `path`, or cancels it.
pub(crate) fn answer_save_dialog(visual: &mut VisualTestContext, path: Option<PathBuf>) {
    assert!(visual.did_prompt_for_new_path(), "the save dialog opens");
    visual.simulate_new_path_selection(|_| path);
    settle_stored_work(visual);
}

/// What the platform was asked to reveal.
pub(crate) fn reveals(cx: &mut TestAppContext) -> Rc<RefCell<Vec<PathBuf>>> {
    let revealed = Rc::new(RefCell::new(Vec::new()));
    let captured = revealed.clone();
    cx.update(|cx| {
        observe_path_reveals(cx, move |path| captured.borrow_mut().push(path.to_owned()))
    });
    revealed
}

/// Collects one field of each event logged on the thread it is the default subscriber of.
struct LoggedField {
    name: &'static str,
    values: Arc<std::sync::Mutex<Vec<String>>>,
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LoggedField {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        struct Value(&'static str, Option<String>);
        impl tracing::field::Visit for Value {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == self.0 {
                    self.1 = Some(format!("{value:?}"));
                }
            }
        }
        let mut value = Value(self.name, None);
        event.record(&mut value);
        if let Some(value) = value.1 {
            self.values
                .lock()
                .expect("the log is not poisoned")
                .push(value);
        }
    }
}

/// The messages of the events logged on the test's thread, the foreground, while the guard
/// lives. Events logged on the tokio runtime's threads are not seen.
pub(crate) fn capture_log_messages() -> (
    Arc<std::sync::Mutex<Vec<String>>>,
    tracing::subscriber::DefaultGuard,
) {
    capture_log_field("message")
}

/// [`capture_log_messages`] for the field `name`, of the events that have it.
pub(crate) fn capture_log_field(
    name: &'static str,
) -> (
    Arc<std::sync::Mutex<Vec<String>>>,
    tracing::subscriber::DefaultGuard,
) {
    use tracing_subscriber::layer::SubscriberExt as _;
    let values = Arc::new(std::sync::Mutex::new(Vec::new()));
    let field = LoggedField {
        name,
        values: Arc::clone(&values),
    };
    let subscriber = tracing_subscriber::registry().with(field);
    (values, tracing::subscriber::set_default(subscriber))
}

// Group chats.

pub(crate) const ADA: &str = "Ada Lovelace";
pub(crate) const BOB: &str = "Bob Builder";

/// How a stored group of Ada Lovelace, Bob Builder, then `others` is set up.
pub(crate) struct GroupSetup {
    pub(crate) mode: ChatMode,
    /// Ada's then Bob's (talkativeness, action value).
    pub(crate) members: [(f32, f32); 2],
    /// The names of the members after Bob.
    pub(crate) others: &'static [&'static str],
}

impl Default for GroupSetup {
    /// Action value mode, where Ada speaks before Bob and both speak once a round.
    fn default() -> Self {
        Self {
            mode: ChatMode::ActionValue,
            members: [(1.0, 0.0), (1.0, 0.5)],
            others: &[],
        }
    }
}

/// Opens the app, configured by `config` and pointed at `api_url`, on a stored group set up as
/// `setup`, as Charles. Its branch is `messages`, each reply by the member it names, and a theme
/// file holds `theme` when given. Returns the session's id.
pub(crate) fn open_group_with(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    setup: GroupSetup,
    messages: &[(Role, Option<&str>, &str)],
    theme: Option<Value>,
) -> (Entity<AppView>, VisualTestContext, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let ada = import_card(&db, ADA_CARD);
    let bob = import_card(&db, BOB_CARD);
    let charles = import_persona(&db, "Charles", "An inventor of engines.");
    let [ada_values, bob_values] = setup.members;
    let member =
        |id: &CharacterId, (talkativeness, action_points): (f32, f32)| CharacterAttachment {
            talkativeness,
            action_points,
            ..CharacterAttachment::new(id.clone())
        };
    let others = setup.others.iter().map(|name| {
        let card = json!({ "name": name, "first_mes": "" }).to_string();
        member(&import_card(&db, &card), (1.0, 0.0))
    });
    let mut session = Session {
        characters: [member(&ada, ada_values), member(&bob, bob_values)]
            .into_iter()
            .chain(others)
            .collect(),
        chat_mode: setup.mode,
        persona: Some(charles),
        ..Session::default()
    };
    let mut parent = None;
    for (role, speaker, text) in messages {
        let speaker = speaker.map(|name| match name {
            ADA => ada.clone(),
            BOB => bob.clone(),
            other => panic!("no member is named {other:?}"),
        });
        let message = adamantine_core::session::Message {
            speaker,
            ..adamantine_core::session::Message::new(*role, (*text).to_owned())
        };
        parent = Some(session.tree.push(parent, message));
    }
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    if let Some(theme) = theme {
        write_theme(theme);
    }
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, visual) = open_chatting_configured(cx, config, api_url, startup);
    (view, visual, id)
}

/// The names of the speakers the stored branch's replies record, in order.
pub(crate) fn stored_speakers(id: &str) -> Vec<Option<String>> {
    let db = stored_database();
    stored_session(id)
        .tree
        .branch_path()
        .into_iter()
        .filter(|message| message.role == Role::Assistant)
        .map(|message| {
            message
                .speaker
                .as_ref()
                .map(|speaker| db.load_character_name(speaker).expect("the name is read"))
        })
        .collect()
}

/// Every member's stored action value, in cast order.
pub(crate) fn stored_action_values(id: &str) -> Vec<f32> {
    stored_session(id)
        .characters
        .iter()
        .map(|member| member.action_points)
        .collect()
}

/// The commands the command drawer lists in a one-character chat: all but those that only steer
/// a group's turns.
pub(crate) fn solo_commands() -> Vec<&'static adamantine_core::commands::CommandInfo> {
    adamantine_core::commands::COMMANDS
        .iter()
        .filter(|command| !adamantine_gui::slash_commands::group_only(command))
        .collect()
}

/// Where the rows of Data & security that report a data operation are laid out.
pub(crate) fn operation_row_bounds(visual: &mut VisualTestContext) -> [Bounds<Pixels>; 4] {
    [
        Row::BackUpNow,
        Row::Verify,
        Row::RebuildIndex,
        Row::ExportDatabase,
    ]
    .map(|row| bounds_of(visual, leak(settings_row_selector(row))))
}

/// What the input at `selector` shows.
pub(crate) fn input_text(visual: &mut VisualTestContext, selector: &'static str) -> String {
    click(visual, selector);
    keys(visual, SELECT_ALL_KEYS);
    keys(visual, COPY_KEYS);
    visual
        .read_from_clipboard()
        .and_then(|item| item.text())
        .expect("the input's text is copied")
}
