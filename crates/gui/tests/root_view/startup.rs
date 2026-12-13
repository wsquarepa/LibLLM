//! Opening the data directory: unlock, askpass, first run, the writer lock, refused
//! directories and what start-up reports once the database is open.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::chat::system_clock;
use adamantine_app::data_dir::{DataDirState, set_up_passkey};
use adamantine_app::os_reauth::AppWindowSlot;
#[cfg(unix)]
use adamantine_app::remembered_device::CredentialStore;
use adamantine_app::settings::{Environment, SettingChange};
use adamantine_app::writer_lock::{WriterLock, WriterLockError};
use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
#[cfg(unix)]
use adamantine_gui::app_view::REMEMBERED_DEVICE_SETTINGS_SELECTOR;
use adamantine_gui::app_view::{
    AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REVEAL_SELECTOR, FeedbackText,
    MACROS_MIGRATED_SELECTOR, Screen, observe_path_reveals,
};
use adamantine_gui::launch::{self, Args, Startup, Target};
use adamantine_gui::panes::CHAT_SELECTOR;
#[cfg(unix)]
use adamantine_gui::screens::TYPE_PASSKEY_SELECTOR;
use adamantine_gui::screens::{
    ERROR_SELECTOR, FIRST_RUN_ERROR_SELECTOR, FIRST_RUN_FORM_SELECTOR, FIRST_RUN_SELECTOR,
    ScreenEvent, UNLOCK_ERROR_SELECTOR, UNLOCK_SELECTOR, WRONG_PASSKEY_MESSAGE,
};
#[cfg(unix)]
use adamantine_gui::settings_modal::SETTINGS_SELECTOR;
use adamantine_gui::startup::{
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, ProcessInputs, init, open_main_window,
};
use adamantine_storage::db::migrations::rewind::stamp_newer_schema;
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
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
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn unlocking_leaves_the_keyboard_to_an_open_dialog(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    visual.update(|window, cx| window.open_dialog(cx, |dialog, _, _| dialog));

    wait_until(&mut visual, |visual| showing_layout(&view, visual));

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
async fn first_run_fits_below_the_title_bar_with_the_keyring_warning(cx: &mut TestAppContext) {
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
        assert!(
            screen.contains(&form.origin) && screen.contains(&form.bottom_right()),
            "{form:?} outside {screen:?}"
        );
    }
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
        view.update(cx, |view, cx| {
            view.change_setting(SettingChange::TlsSkipVerify(true), cx);
        });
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
        .set(&remembered_account(), &[3])
        .expect("the entry is written");
    let (_window, view, mut visual) =
        open_with_config(cx, remembering_config(), startup, &store, Some(program));

    wait_until(&mut visual, |visual| showing_layout(&view, visual));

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
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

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
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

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
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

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
                environment: Environment::default(),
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
