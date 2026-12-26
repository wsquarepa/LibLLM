//! Opening the data directory: unlock, askpass, first run, the writer lock, refused
//! directories and what start-up reports once the database is open.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
#[cfg(unix)]
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::backup_points::back_up_now;
use adamantine_app::chat::system_clock;
use adamantine_app::data_dir::{DataDirState, classify, cli_command, set_up_passkey};
use adamantine_app::os_reauth::AppWindowSlot;
#[cfg(unix)]
use adamantine_app::remembered_device::CredentialStore;
use adamantine_app::settings::{Environment, SettingChange};
use adamantine_app::writer_lock::{WriterLock, WriterLockError};
use adamantine_core::config::{BackupConfig, Config};
use adamantine_core::crypto::DerivedKey;
#[cfg(unix)]
use adamantine_gui::app_view::REMEMBERED_DEVICE_SETTINGS_SELECTOR;
use adamantine_gui::app_view::{
    AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REVEAL_SELECTOR, FeedbackText,
    MACROS_MIGRATED_SELECTOR, Screen, observe_path_reveals,
};
use adamantine_gui::launch::{self, Args, Failure, Startup, Target};
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::screens::{
    ERROR_SELECTOR, ERROR_TITLE_SELECTOR, FIRST_RUN_ERROR_SELECTOR, FIRST_RUN_FORM_SELECTOR,
    FIRST_RUN_SELECTOR, QUIT_SELECTOR, SET_PASSKEY_SELECTOR, ScreenEvent, UNLOCK_ERROR_SELECTOR,
    UNLOCK_SELECTOR, USE_PLAINTEXT_SELECTOR, WRONG_PASSKEY_MESSAGE, said_line_selector,
};
#[cfg(unix)]
use adamantine_gui::screens::{
    FINISHING_EARLIER_ATTEMPT, TYPE_PASSKEY_SELECTOR, UNLOCK_BUTTON_SELECTOR,
};
#[cfg(unix)]
use adamantine_gui::settings_modal::SETTINGS_SELECTOR;
use adamantine_gui::startup::{
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, ProcessInputs, init, open_main_window,
};
use adamantine_storage::db::migrations::rewind::stamp_newer_schema;
use gpui::{Entity, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size};
use gpui_component::WindowExt as _;
#[cfg(unix)]
use tempfile::TempDir;

use crate::support::*;

#[gpui::test]
async fn a_plaintext_directory_opens_straight_into_the_layout(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    assert!(showing_layout(&view, &visual));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert!(view.read_with(&visual, |view, _| view.keys().is_none()));
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn a_wrong_passkey_is_refused_inline_and_a_retry_unlocks(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, CHAT_SELECTOR), None);
    let screen = unlock_screen(&view, &visual);
    let slot = bounds_of(&mut visual, UNLOCK_ERROR_SELECTOR);

    visual.simulate_input("not the passkey");
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert_eq!(
        screen.read_with(&visual, |screen, _| screen.error().map(str::to_owned)),
        Some(WRONG_PASSKEY_MESSAGE.to_owned())
    );
    assert_eq!(bounds_of(&mut visual, UNLOCK_ERROR_SELECTOR), slot);
    let details = details_of(&said_line_selector(UNLOCK_ERROR_SELECTOR));
    assert_eq!(
        rendered(&mut visual, details),
        None,
        "the line shows the whole refusal, so Details has nothing to add"
    );
    assert!(!showing_layout(&view, &visual));
    let focus = screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx));
    assert!(
        visual.update(|window, _| focus.is_focused(window)),
        "the passkey field keeps focus"
    );

    visual.simulate_input(PASSKEY);
    visual.run_until_parked();
    assert_eq!(
        screen.read_with(&visual, |screen, _| screen.error().map(str::to_owned)),
        None,
        "the refusal goes once a correction is typed"
    );
    assert_eq!(bounds_of(&mut visual, UNLOCK_ERROR_SELECTOR), slot);
    visual.simulate_keystrokes("enter");
    wait_for_layout(&view, &mut visual);

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn unlocking_leaves_the_keyboard_to_an_open_dialog(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    visual.update(|window, cx| window.open_dialog(cx, |dialog, _, _| dialog));

    wait_for_layout(&view, &mut visual);

    assert!(dialog_open(&mut visual));
    assert!(!composer_focused(&view, &mut visual));
}

fn stored_database() -> Vec<u8> {
    std::fs::read(adamantine_config::data_dir().join("data.db")).expect("the database is read")
}

/// Gives the database of the data directory the schema version of a newer build, and returns
/// its bytes.
fn stamped_by_a_newer_build(key: Option<&DerivedKey>) -> Vec<u8> {
    let connection = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    if let Some(key) = key {
        connection
            .execute_batch(&key.key_pragma())
            .expect("the key is set");
    }
    stamp_newer_schema(&connection).expect("the newer version is stored");
    drop(connection);
    stored_database()
}

#[gpui::test]
async fn a_plaintext_database_of_a_newer_build_is_refused_on_the_error_screen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let before = stamped_by_a_newer_build(None);

    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert!(rendered(&mut visual, ERROR_SELECTOR).is_some());
    let message = error_message(&view, &visual);
    assert!(message.contains("update the app to open it"), "{message}");
    assert!(stored_database() == before);
}

#[gpui::test]
async fn an_encrypted_database_of_a_newer_build_is_refused_on_the_unlock_screen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let (_, keys) = set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    let before = stamped_by_a_newer_build(Some(keys.db_key()));
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let message = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(message.contains("update the app to open it"), "{message}");
    assert!(rendered(&mut visual, UNLOCK_ERROR_SELECTOR).is_some());
    assert!(stored_database() == before);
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

#[cfg(unix)]
#[gpui::test]
async fn a_passkey_from_askpass_unlocks_straight_into_the_layout(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _tools) = open_with_askpass_script(cx, &format!("echo '{PASSKEY}'"));

    wait_for_layout(&view, &mut visual);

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
    wait_for_layout(&view, &mut visual);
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
async fn first_run_scrolls_to_its_last_line_in_the_smallest_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) =
        open_with_store(cx, first_run_startup(), &in_memory_store(), None);
    // A floating Linux window uses 20 px on each side for its shadow.
    for frame in [0., 40.] {
        visual.simulate_resize(size(
            px(MIN_WINDOW_WIDTH - frame),
            px(MIN_WINDOW_HEIGHT - frame),
        ));
        visual.run_until_parked();
        let screen = bounds_of(&mut visual, FIRST_RUN_SELECTOR);
        let form = bounds_of(&mut visual, FIRST_RUN_FORM_SELECTOR);
        assert_eq!(form.intersect(&screen).size.width, form.size.width);
        assert_eq!(form.top(), screen.top());

        let scroll_by = |visual: &mut VisualTestContext, height| {
            visual.simulate_event(ScrollEvent {
                position: screen.center(),
                delta: ScrollDelta::Pixels(point(px(0.), height)),
                ..ScrollEvent::default()
            });
            bounds_of(visual, FIRST_RUN_FORM_SELECTOR)
        };
        let end = scroll_by(&mut visual, -screen.size.height);
        assert_eq!(end.bottom(), screen.bottom());
        scroll_by(&mut visual, screen.size.height);

        press_until_focused(&mut visual, "tab", "Use without encryption");
        let plaintext = bounds_of(&mut visual, USE_PLAINTEXT_SELECTOR);
        assert!(plaintext.bottom() <= screen.bottom(), "{plaintext:?}");
        scroll_by(&mut visual, screen.size.height);
    }
}

#[gpui::test]
async fn using_no_encryption_stands_apart_from_the_passkey_form(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, first_run_startup());
    let form = bounds_of(&mut visual, FIRST_RUN_FORM_SELECTOR);
    let set_passkey = bounds_of(&mut visual, SET_PASSKEY_SELECTOR);
    let plaintext = bounds_of(&mut visual, USE_PLAINTEXT_SELECTOR);
    let error = bounds_of(&mut visual, FIRST_RUN_ERROR_SELECTOR);

    assert_eq!(form.size.width, px(380.));
    assert_eq!(set_passkey.top() - error.bottom(), px(12.));
    assert_eq!(plaintext.top() - set_passkey.bottom(), px(24.));
}

#[gpui::test]
async fn a_passkey_pasted_with_its_line_end_unlocks(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());

    paste_into_focus(&mut visual, &format!("{PASSKEY}\r\n"));
    unlock_with_typed_passkey(&view, &mut visual, "");

    assert!(showing_layout(&view, &visual));
}

#[gpui::test]
async fn a_first_passkey_pasted_with_its_line_end_is_the_one_typed_later(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app_with(cx, Config::default(), first_run_startup());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let pasted = format!("{PASSKEY}\n");
    paste_into_focus(&mut visual, &pasted);
    press(&mut visual, "tab");
    paste_into_focus(&mut visual, &pasted);
    press(&mut visual, "enter");
    wait_for_layout(&view, &mut visual);
    close_app(window, view, visual, cx);

    let (view, mut visual) = relaunch(cx);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);

    assert!(showing_layout(&view, &visual));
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
    wait_for_layout(&view, &mut visual);

    let dir = adamantine_config::data_dir();
    assert!(dir.join(".salt").is_file());
    assert!(dir.join("data.db").is_file());
    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    assert_typing_reaches_the_composer(&view, &mut visual);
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
    let slot = bounds_of(&mut visual, FIRST_RUN_ERROR_SELECTOR);

    visual.simulate_input(PASSKEY);
    let confirmation = screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx));
    visual.update(|window, cx| confirmation.focus(window, cx));
    visual.simulate_input("something else");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();

    assert_eq!(bounds_of(&mut visual, FIRST_RUN_ERROR_SELECTOR), slot);
    assert_eq!(
        screen.read_with(&visual, |screen, _| screen.error().map(str::to_owned)),
        Some("The passkeys do not match".to_owned())
    );
    assert!(!adamantine_config::data_dir().join(".salt").exists());
    assert!(!showing_layout(&view, &visual));

    visual.simulate_input("!");
    visual.run_until_parked();
    assert_eq!(
        screen.read_with(&visual, |screen, _| screen.error().map(str::to_owned)),
        None,
        "the refusal goes once a correction is typed"
    );
    assert_eq!(bounds_of(&mut visual, FIRST_RUN_ERROR_SELECTOR), slot);
}

#[gpui::test]
async fn first_run_can_go_without_encryption(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, first_run_startup());
    let screen = first_run_screen(&view, &visual);

    screen.update(&mut visual, |_, cx| cx.emit(ScreenEvent::UsePlaintext));
    assert!(
        view.read_with(&visual, |view, cx| view.is_busy(cx)),
        "the database is created off the foreground"
    );
    wait_for_layout(&view, &mut visual);

    let dir = adamantine_config::data_dir();
    assert!(showing_layout(&view, &visual));
    assert!(dir.join("data.db").is_file());
    assert!(!dir.join(".salt").exists());
    assert!(view.read_with(&visual, |view, _| view.keys().is_none()));
    assert_typing_reaches_the_composer(&view, &mut visual);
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
        message.contains(&format!("process {}", std::process::id())),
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
async fn nothing_writes_the_config_before_the_directory_is_open(cx: &mut TestAppContext) {
    type Launch = fn(&std::path::Path) -> (Startup, Option<WriterLock>);
    let launches: [(&str, Launch); 3] = [
        ("held by another process", |dir| {
            let (startup, holder) = held_dir_startup(dir);
            (startup, Some(holder))
        }),
        ("locked", |_| (encrypted_dir_startup(), None)),
        ("not set up", |_| (first_run_startup(), None)),
    ];
    for (directory, launch) in launches {
        let data_dir = isolated_data_dir();
        let (startup, _holder) = launch(data_dir.path());
        let (window, view) = open_app_with(cx, Config::default(), startup);

        cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
        cx.executor().advance_clock(Duration::from_secs(1));
        change_setting(cx, window.into(), &view, SettingChange::TlsSkipVerify(true));
        settle_config_writes(cx);

        assert!(!adamantine_config::config_path().exists(), "{directory}");
    }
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

/// Quitting part-way would leave a directory that is neither set up nor a first run. One that
/// another program filled meanwhile cannot be set up, and the window still closes.
#[gpui::test]
async fn closing_waits_for_the_first_set_up_to_end(cx: &mut TestAppContext) {
    for (choice, filled_meanwhile, left) in [
        (ScreenEvent::SetPasskey, false, DataDirState::Encrypted),
        (ScreenEvent::SetPasskey, true, DataDirState::Plaintext),
        (ScreenEvent::UsePlaintext, false, DataDirState::Plaintext),
    ] {
        let _data_dir = isolated_data_dir();
        let dir = adamantine_config::data_dir();
        let (view, mut visual) = open_visual_app_with(cx, first_run_startup());
        let screen = first_run_screen(&view, &visual);
        visual.simulate_input(PASSKEY);
        let confirmation = screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx));
        visual.update(|window, cx| window.focus(&confirmation, cx));
        visual.simulate_input(PASSKEY);
        if filled_meanwhile {
            std::fs::write(dir.join("data.db"), "another program's").expect("the file is written");
        }
        screen.update(&mut visual, |_, cx| cx.emit(choice));

        assert!(!visual.simulate_close(), "the window waits for {choice:?}");
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

        assert_eq!(
            classify(&dir).expect("the directory is classified"),
            left,
            "{choice:?}"
        );
    }
}

/// What [`AppView::opening_turns`] counts besides the attempts: the view and the test.
#[cfg(unix)]
const VIEW_AND_TEST: usize = 2;
/// An attempt counts once from its start to its end, and once more while it waits for its turn to
/// open the database or has it.
#[cfg(unix)]
const OPENING: usize = 2;

/// An askpass program that waits for [`HungAskpass::answer`], then runs a shell command.
#[cfg(unix)]
struct HungAskpass {
    program: PathBuf,
    tools: TempDir,
}

#[cfg(unix)]
impl HungAskpass {
    fn then(command: &str) -> Self {
        let tools = tempfile::tempdir().expect("askpass dir");
        let release = tools.path().join("release");
        let program = askpass_script(
            tools.path(),
            &format!(
                // It ends with its folder too, so a failing test does not leave the app waiting.
                "while [ -d '{}' ] && [ ! -e '{}' ]; do sleep 0.02; done\n{command}",
                tools.path().display(),
                release.display()
            ),
        );
        Self { program, tools }
    }

    fn answer(&self) {
        std::fs::write(self.tools.path().join("release"), "").expect("the program is released");
    }
}

/// [`wait_until`] once the window, and its context, are gone.
#[cfg(unix)]
fn wait_without_window(cx: &mut TestAppContext, done: impl Fn() -> bool) {
    for _ in 0..WAIT_STEPS {
        cx.run_until_parked();
        if done() {
            return;
        }
        std::thread::sleep(WAIT_STEP);
    }
    panic!("the app did not settle within {WAIT_STEPS} polls");
}

/// The length of the database file, which [`leave_unimportable_presets_for_the_next_open`] leaves
/// empty for the next open to fill.
#[cfg(unix)]
fn database_length() -> u64 {
    std::fs::metadata(adamantine_config::data_dir().join("data.db"))
        .expect("the database file exists")
        .len()
}

#[cfg(unix)]
#[gpui::test]
async fn an_askpass_that_answers_after_the_user_typed_instead_changes_nothing(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    for late_answer in ["echo 'too late' >&2\nexit 1", &format!("echo '{PASSKEY}'")] {
        let _data_dir = isolated_data_dir();
        let startup = encrypted_dir_startup();
        leave_unimportable_presets_for_the_next_open();
        let askpass = HungAskpass::then(late_answer);
        let (window, view) = open_app_with_askpass(
            cx,
            Config::default(),
            startup,
            Some(askpass.program.clone()),
        );
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(view.read_with(&visual, |view, cx| view.is_busy(cx)));
        let places = |visual: &mut VisualTestContext| {
            [NARROWEST, (1200., 800.)].map(|window| {
                resize(visual, window);
                bounds_of(visual, UNLOCK_BUTTON_SELECTOR)
            })
        };
        let waiting = places(&mut visual);

        click(&mut visual, TYPE_PASSKEY_SELECTOR);

        assert!(is_idle(&view, &mut visual));
        assert_eq!(places(&mut visual), waiting);
        assert_eq!(rendered(&mut visual, TYPE_PASSKEY_SELECTOR), None);
        let screen = unlock_screen(&view, &visual);
        let focus = screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx));
        assert!(visual.update(|window, _| focus.is_focused(window)));

        let turns = view.read_with(&visual, |view, _| view.opening_turns());
        askpass.answer();
        wait_until(&mut visual, |_| Arc::strong_count(&turns) == VIEW_AND_TEST);
        visual.run_until_parked();

        assert!(is_idle(&view, &mut visual));
        assert_eq!(unlock_error(&view, &visual), None, "{late_answer}");
        assert!(!showing_layout(&view, &visual));
        assert_eq!(database_length(), 0, "the late answer opened the database");

        visual.simulate_input(PASSKEY);
        visual.simulate_keystrokes("enter");
        wait_for_layout(&view, &mut visual);
        assert_unimported_presets_are_named(&mut visual, &feedback);
        close_app(window, view, visual, cx);
    }
}

#[cfg(unix)]
#[gpui::test]
async fn an_askpass_that_answers_after_the_window_closed_leaves_the_directory_to_others(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    leave_unimportable_presets_for_the_next_open();
    let askpass = HungAskpass::then(&format!("echo '{PASSKEY}'"));
    let (window, view) = open_app_with_askpass(
        cx,
        Config::default(),
        startup,
        Some(askpass.program.clone()),
    );
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let turns = view.read_with(&visual, |view, _| view.opening_turns());
    close_app(window, view, visual, cx);

    let _other = WriterLock::acquire(data_dir.path()).expect("the lock is free again");
    askpass.answer();
    wait_without_window(cx, || Arc::strong_count(&turns) == 1);

    assert_eq!(
        database_length(),
        0,
        "the database was opened without the lock"
    );
}

/// The unlock is given up on while it opens the database, which cannot be interrupted. The next one
/// must not import, and report, the same files beside it.
#[cfg(unix)]
#[gpui::test]
async fn an_unlock_given_up_on_as_it_opens_the_database_reports_once_and_frees_the_lock(
    cx: &mut TestAppContext,
) {
    for typed_meanwhile in [true, false] {
        let feedback = capture_feedback(cx);
        let data_dir = isolated_data_dir();
        let startup = encrypted_dir_startup();
        leave_unimportable_presets_for_the_next_open();
        let mut held = HeldFile::new(data_dir.path().join(UNIMPORTABLE_PRESETS[0].0));
        let tools = tempfile::tempdir().expect("askpass dir");
        let program = askpass_script(tools.path(), &format!("echo '{PASSKEY}'"));
        let (window, view) = open_app_with_askpass(cx, Config::default(), startup, Some(program));
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        wait_until(&mut visual, |_| held.has_reader());
        click(&mut visual, TYPE_PASSKEY_SELECTOR);
        visual.simulate_input(PASSKEY);
        let turns = view.read_with(&visual, |view, _| view.opening_turns());
        let settled_at = |visual: &mut VisualTestContext, attempts: usize| {
            wait_until(visual, |_| {
                Arc::strong_count(&turns) == VIEW_AND_TEST + attempts
            });
        };
        if typed_meanwhile {
            visual.simulate_keystrokes("enter");
            let screen = unlock_screen(&view, &visual);
            let progress = screen.read_with(&visual, |screen, _| screen.progress());
            assert_eq!(progress, FINISHING_EARLIER_ATTEMPT);
            settled_at(&mut visual, 2 * OPENING);
        }

        held.release();

        if !typed_meanwhile {
            settled_at(&mut visual, 0);
            visual.run_until_parked();
            assert!(!showing_layout(&view, &visual));
            assert_eq!(*feedback.borrow(), []);
            visual.simulate_keystrokes("enter");
        }
        wait_for_layout(&view, &mut visual);
        assert_unimported_presets_are_named(&mut visual, &feedback);
        close_app(window, view, visual, cx);
        WriterLock::acquire(data_dir.path()).expect("the lock is free again");
    }
}

#[cfg(unix)]
#[gpui::test]
async fn an_unlock_that_outlives_the_window_keeps_the_lock_until_it_ends(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    leave_unimportable_presets_for_the_next_open();
    let mut held = HeldFile::new(data_dir.path().join(UNIMPORTABLE_PRESETS[0].0));
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |_| held.has_reader());
    close_app(window, view, visual, cx);

    let while_opening = WriterLock::acquire(data_dir.path());
    held.release();

    assert!(
        matches!(while_opening, Err(WriterLockError::Held { .. })),
        "the database was being opened without the lock"
    );
    wait_without_window(cx, || WriterLock::acquire(data_dir.path()).is_ok());
}

/// The size of a page of the database.
const PAGE: usize = 4096;

/// Damage to the first page looks like a wrong passkey, and a file cut short does not.
#[gpui::test]
async fn a_damaged_database_names_the_way_back_where_there_are_backups(cx: &mut TestAppContext) {
    let mut unlock_error_of = |damage: &dyn Fn(&std::path::Path), typed: &str, backups: bool| {
        let dir = isolated_data_dir();
        let startup = encrypted_dir_startup();
        if backups {
            back_up_now(
                dir.path(),
                Some(&derived_keys(PASSKEY)),
                &BackupConfig::default(),
            )
            .expect("a point is taken");
        }
        damage(&dir.path().join("data.db"));
        let (view, mut visual) = open_visual_app_with(cx, startup);
        unlock_with_typed_passkey(&view, &mut visual, typed);
        unlock_error(&view, &visual).expect("the unlock is refused")
    };
    let scramble = |path: &std::path::Path| {
        let mut bytes = std::fs::read(path).expect("the database reads");
        bytes[16..PAGE].fill(0x5a);
        std::fs::write(path, bytes).expect("the database is written");
    };
    let cut = |path: &std::path::Path| {
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_len(2 * PAGE as u64))
            .expect("the database is cut short");
    };
    for (error, expected) in [
        (
            unlock_error_of(&scramble, PASSKEY, true),
            WRONG_PASSKEY_MESSAGE,
        ),
        (
            unlock_error_of(&|_| (), "a typo", true),
            WRONG_PASSKEY_MESSAGE,
        ),
        (
            unlock_error_of(&cut, PASSKEY, true),
            "The database is damaged.",
        ),
    ] {
        let (first_line, details) = error.split_once('\n').expect("Details says more");
        assert_eq!(first_line, expected);
        assert_eq!(
            details.starts_with("Check Caps Lock and the keyboard layout"),
            expected == WRONG_PASSKEY_MESSAGE,
            "{error}"
        );
        assert!(
            details.contains("A restore replaces your current sessions"),
            "{error}"
        );
        assert!(details.contains("recover restore <id>"), "{error}");
    }
    assert_eq!(
        unlock_error_of(&|_| (), "a typo", false),
        WRONG_PASSKEY_MESSAGE
    );
}

/// A screen reader reads the alert out as it appears, after every typo.
#[gpui::test]
async fn a_wrong_passkey_is_announced_without_the_advice_behind_details(cx: &mut TestAppContext) {
    let dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    let keys = derived_keys(PASSKEY);
    back_up_now(dir.path(), Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_accessibility_activation();

    unlock_with_typed_passkey(&view, &mut visual, "a typo");
    draw_again(&mut visual);

    let spoken = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    assert!(spoken.contains(WRONG_PASSKEY_MESSAGE), "{spoken}");
    assert!(!spoken.contains("Caps Lock"), "{spoken}");
}

#[gpui::test]
async fn details_of_a_wrong_passkey_put_each_command_on_a_line_of_its_own(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    let keys = derived_keys(PASSKEY);
    back_up_now(dir.path(), Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, "a typo");

    click(
        &mut visual,
        details_of(&said_line_selector(UNLOCK_ERROR_SELECTOR)),
    );

    let command = cli_command(dir.path());
    let expected = FeedbackText::Report {
        title: WRONG_PASSKEY_MESSAGE,
        body: format!(
            "Check Caps Lock and the keyboard layout, and whether the passkey was changed.\n\n\
             If you are sure it is right, the database or its .salt file may be damaged. A \
             restore replaces your current sessions with those of the backup. To do that, close \
             this app. The first command shows the backups, the second brings one back:\n\
             {command} recover list\n{command} recover restore <id>"
        )
        .into(),
    };
    assert_eq!(shown.borrow().last(), Some(&expected));
}

#[gpui::test]
async fn a_damaged_plaintext_database_names_the_way_back(cx: &mut TestAppContext) {
    let dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(1);
    std::fs::write(dir.path().join("data.db"), b"not a database").expect("the file is damaged");

    let (view, mut visual) = open_visual_app_with(cx, startup);

    wait_until(&mut visual, |visual| is_idle(&view, visual));
    let message = error_message(&view, &visual);
    assert!(
        message.contains("--no-encrypt recover restore <id>"),
        "{message}"
    );
}

/// Once the salt is back, the commands for a plaintext directory are refused.
#[gpui::test]
async fn an_encrypted_directory_that_lost_its_salt_is_told_to_put_it_back_first(
    cx: &mut TestAppContext,
) {
    let dir = isolated_data_dir();
    drop(encrypted_dir_startup());
    let keys = derived_keys(PASSKEY);
    back_up_now(dir.path(), Some(&keys), &BackupConfig::default()).expect("a point is taken");
    std::fs::remove_file(dir.path().join(".salt")).expect("the salt is lost");

    let startup = launch::acquire(&Target::explicit(dir.path()));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    wait_until(&mut visual, |visual| is_idle(&view, visual));
    let message = error_message(&view, &visual);
    let salt = message.find("put the .salt file back first");
    let commands = message.find("recover restore <id>");
    assert!(salt.is_some() && salt < commands, "{message}");
    assert!(!message.contains("--no-encrypt"), "{message}");
}

/// A set-up would create a new salt, and no backup would ever say again that the old one is lost.
#[gpui::test]
async fn encrypted_backups_that_lost_their_salt_and_database_show_the_error_screen_not_the_first_run(
    cx: &mut TestAppContext,
) {
    let dir = isolated_data_dir();
    let (database, keys) =
        set_up_passkey(dir.path(), passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(dir.path(), Some(&keys), &BackupConfig::default()).expect("a point is taken");
    for lost in [".salt", "data.db"] {
        std::fs::remove_file(dir.path().join(lost)).expect("the file is removed");
    }
    let before = snapshot(dir.path());

    for target in [
        Target::platform_default(dir.path()),
        Target::explicit(dir.path()),
    ] {
        let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&target));

        assert!(
            rendered(&mut visual, ERROR_SELECTOR).is_some(),
            "{target:?}"
        );
        assert!(rendered(&mut visual, FIRST_RUN_SELECTOR).is_none());
        let message = error_message(&view, &visual);
        assert!(
            message.contains(".salt is missing, and no encrypted backup opens without it"),
            "{target:?}: {message}"
        );
        assert!(message.contains("start fresh"), "{message}");
        assert_eq!(snapshot(dir.path()), before, "{target:?}");
    }
}

#[gpui::test]
async fn a_long_error_leaves_quit_in_the_smallest_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let message = format!(
        "the database in /{} is damaged",
        "a-long-folder/".repeat(100)
    );
    let (_view, mut visual) = open_visual_app_with(cx, Startup::Failed(Failure::fatal(message)));

    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let screen = bounds_of(&mut visual, ERROR_SELECTOR);
    for part in [ERROR_TITLE_SELECTOR, QUIT_SELECTOR] {
        let shown = bounds_of(&mut visual, part);
        assert!(
            screen.contains(&shown.origin) && screen.contains(&shown.bottom_right()),
            "{part} at {shown:?} is outside {screen:?}"
        );
    }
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
        .set(&remembered_account(), &[3])
        .expect("the entry is written");
    let (_window, view, mut visual) =
        open_with_config(cx, remembering_config(), startup, &store, Some(program));

    wait_for_layout(&view, &mut visual);

    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_toast_mentions(
        &feedback,
        &["Remembered device not used: ", "unknown format version (3)"],
    );
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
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
    wait_for_layout(&view, &mut visual);

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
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

/// One sticky toast counts the files and Details names each file and its problem.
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
    assert_toast_text(feedback, "2 files stay on disk.");
    click(visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(feedback, "Preset files were not imported", &expected);
    assert_toast_stays(visual);
    for (file, _) in UNIMPORTABLE_PRESETS {
        assert!(adamantine_config::data_dir().join(file).exists(), "{file}");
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
    wait_for_layout(&view, &mut visual);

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
    wait_for_layout(&view, &mut visual);

    assert_unimported_presets_are_named(&mut visual, &feedback);
}

#[gpui::test]
async fn a_regex_table_added_after_the_import_is_saved_beside_the_config_and_named_in_a_sticky_toast(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let revealed = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
    let observed = revealed.clone();
    cx.update(|cx| {
        observe_path_reveals(cx, move |path| observed.borrow_mut().push(path.to_owned()))
    });
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let directory = adamantine_config::data_dir();
    let config = directory.join("config.toml");
    let table =
        "# added late\n[[regex]]\nname = \"late\"\npattern = \"colour\"\nreplacement = \"color\"\n";
    std::fs::write(&config, table).expect("the config is written");

    let (view, mut visual) = open_visual_app_with(cx, startup);
    wait_for_layout(&view, &mut visual);

    let saved: Vec<PathBuf> = std::fs::read_dir(&directory)
        .expect("the data directory is listed")
        .map(|entry| entry.expect("an entry is read").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("regex-rules-not-imported-"))
        })
        .collect();
    let [file] = saved.as_slice() else {
        panic!("expected one file for the removed entries, found {saved:?}");
    };
    assert_eq!(
        std::fs::read_to_string(file).expect("the saved entries are read"),
        table
    );
    advance_feedback_clock(&visual, Duration::from_secs(60));
    assert_eq!(toast_count(&mut visual), 1);
    assert_toast_mentions(
        &feedback,
        &[
            r#"late: "colour" → "color""#,
            "Library › Regex rules",
            &file.display().to_string(),
        ],
    );
    click(&mut visual, FEEDBACK_REVEAL_SELECTOR);
    assert_eq!(revealed.borrow().as_slice(), std::slice::from_ref(file));
    assert_toast_stays(&mut visual);
    assert_eq!(
        std::fs::read_to_string(&config).expect("the config is read"),
        ""
    );
}

#[gpui::test]
async fn a_macro_table_added_after_the_import_is_named_in_a_sticky_toast_that_opens_macros(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let config = adamantine_config::data_dir().join("config.toml");
    std::fs::write(&config, "[macros]\nlate = \"Say {{1}}\"\n").expect("the config is written");

    let (view, mut visual) = open_visual_app_with(cx, startup);
    wait_for_layout(&view, &mut visual);

    assert_eq!(
        std::fs::read_to_string(&config).expect("the config is read"),
        ""
    );
    advance_feedback_clock(&visual, Duration::from_secs(60));
    assert_eq!(toast_count(&mut visual), 1);
    assert_toast_mentions(
        &feedback,
        &[
            r#"Macro "late" (template "Say {{1}}") was removed from config.toml without being imported"#,
        ],
    );
    click(&mut visual, MACROS_MIGRATED_SELECTOR);
    assert!(view.read_with(&visual, |view, cx| {
        view.library()
            .is_some_and(|library| library.read(cx).filter_label() == "Filter macros")
    }));
    assert_toast_stays(&mut visual);
}

#[gpui::test]
async fn plaintext_startup_shows_busy_until_the_database_opens(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    cx.executor().allow_parking();
    let opening = cx.update(|cx| {
        init(cx).expect("GUI initialises");
        open_main_window(
            cx,
            Config::default(),
            startup,
            dev_update_check(),
            ProcessInputs {
                environment: Environment::default()
                    .with_fallback_api_url(CLOSED_API_URL.to_owned()),
                askpass: None,
                credential_store: None,
                authenticator: no_os_check(),
                prompt_owner: AppWindowSlot::default(),
                policy_installer: None,
                clock: system_clock(),
            },
        )
    });
    let window = opening.await.expect("main window opens");
    let view = cx.update(|cx| {
        let view = window
            .read(cx)
            .expect("window is open")
            .view()
            .clone()
            .downcast::<AppView>()
            .expect("root hosts the app view");
        assert!(view.read(cx).is_busy(cx));
        assert!(view.read(cx).database().is_none());
        view
    });

    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait_for_layout(&view, &mut visual);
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
