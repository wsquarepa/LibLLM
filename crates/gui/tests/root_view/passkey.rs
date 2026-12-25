//! Changing the passkey, from its dialog and from Settings, and resolving an interrupted change.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(unix)]
use std::time::Duration;

use adamantine_app::backup_points::back_up_now;
use adamantine_app::data_dir::set_up_passkey;
use adamantine_app::data_operation::DataOperation;
use adamantine_app::os_reauth::ScriptedAuthenticator;
use adamantine_app::remembered_device::{self, CredentialStore, CredentialStoreError, Gate};
use adamantine_app::sessions_store::{self};
use adamantine_app::settings::Environment;
use adamantine_app::writer_lock::WriterLock;
use adamantine_backup::index::BackupType;
use adamantine_core::config::{BackupConfig, Config};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, FEEDBACK_DETAILS_SELECTOR, FeedbackText, Screen};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::launch::{self, Target};
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::passkey_dialog::{
    CANCEL_PASSKEY_SELECTOR, CHANGE_PASSKEY_SELECTOR, PASSKEY_DIALOG_ERROR_SELECTOR,
    PASSKEY_DIALOG_SELECTOR,
};
use adamantine_gui::screens::{
    QUIT_SELECTOR, REMEMBER_SELECTOR, UNLOCK_SELECTOR, WRONG_PASSKEY_MESSAGE,
};
use adamantine_gui::settings_modal::{
    BACK_UP_NOW_SELECTOR, CLOSE_SELECTOR, OPEN_PASSKEY_DIALOG_SELECTOR, Row, SETTINGS_SELECTOR,
    Section,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use gpui_component::WindowExt as _;
use gpui_component::input::{AnyInputState, InputState};
use tokio::runtime::Runtime;
use zeroize::Zeroizing;

use crate::support::*;

/// Unlocks an encrypted directory, opens Settings and starts a passkey change there.
fn open_passkey_form_in_settings(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    (view, visual)
}

#[gpui::test]
async fn change_passkey_opens_in_place_in_settings_and_cancel_returns_to_its_button(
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

    click(&mut visual, CANCEL_PASSKEY_SELECTOR);

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    assert_eq!(rendered(&mut visual, PASSKEY_DIALOG_SELECTOR), None);
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    activate_focused(&mut visual);
    assert!(
        view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_some()),
        "the focus is back on Change passkey"
    );
}

#[gpui::test]
async fn escape_leaves_the_passkey_form_and_then_closes_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);
    type_text(&mut visual, "typed into the current passkey");

    keys(&mut visual, "escape");

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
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
    let buttons = [CANCEL_PASSKEY_SELECTOR, CHANGE_PASSKEY_SELECTOR];
    let idle = buttons.map(|button| bounds_of(&mut visual, button));

    click(&mut visual, CHANGE_PASSKEY_SELECTOR);
    assert_eq!(buttons.map(|button| bounds_of(&mut visual, button)), idle);
    keys(&mut visual, "enter escape");
    click(&mut visual, CANCEL_PASSKEY_SELECTOR);
    click(&mut visual, CLOSE_SELECTOR);
    assert!(form.read_with(&visual, |form, _| form.is_busy()));
    assert!(rendered(&mut visual, PASSKEY_DIALOG_SELECTOR).is_some());
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::PasskeyChange)
    );

    release.send(()).expect("the store is waiting");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| view.passkey_dialog(cx).is_none())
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

/// Unlocks an encrypted directory, types "Not sent" in the composer and changes the passkey, whose
/// worker panics, so that the database is not handed back and the error screen shows.
fn lose_the_database_over_an_unsent_message(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext) {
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
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    type_message(&mut visual, "Not sent");
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    click(&mut visual, CHANGE_PASSKEY_SELECTOR);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            matches!(view.screen(), Screen::Error(screen)
                if screen.read(cx).message().contains("not handed back by the passkey change"))
        })
    });
    (view, visual)
}

#[gpui::test]
async fn a_passkey_change_worker_panic_shows_the_fatal_screen_and_releases_the_lock(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();

    let (view, mut visual) = lose_the_database_over_an_unsent_message(cx);

    assert!(!dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    WriterLock::acquire(data_dir.path()).expect("the failed worker released the writer lock");
}

#[gpui::test]
async fn quit_on_the_error_screen_asks_about_an_unsent_message(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = lose_the_database_over_an_unsent_message(cx);

    click(&mut visual, QUIT_SELECTOR);

    assert!(last_question(&feedback).contains("is not sent"));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn an_unencrypted_directory_lists_no_passkey_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    assert!(!row_shown(&mut visual, Row::Passkey));

    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "passkey");

    assert!(!row_shown(&mut visual, Row::Passkey));
}

#[gpui::test]
async fn an_interrupted_passkey_change_is_resolved_right_after_unlock(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = interrupted_passkey_change_startup();
    let before_the_change = backup_index_bytes();
    assert!(rekey_journal_path().exists());
    let (view, mut visual) = open_visual_app_with(cx, startup);

    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    wait_until(&mut visual, |_| !rekey_journal_path().exists());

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
    let before_the_change = backup_index_bytes();
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    unlock_with_typed_passkey(&view, &mut visual, NEW_PASSKEY);
    wait_until(&mut visual, |_| !rekey_journal_path().exists());

    let verified = adamantine_backup::verify::verify_chain(&dir, Some(&new_keys), None, true)
        .expect("the index opens");
    assert_eq!(verified.errors, Vec::<String>::new());
    assert_ne!(
        backup_index_bytes(),
        before_the_change,
        "the index takes the new passkey"
    );
    assert_eq!(*feedback.borrow(), []);
}

fn passkey_form(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<adamantine_gui::passkey_dialog::PasskeyDialog> {
    view.read_with(visual, |view, cx| {
        view.passkey_dialog(cx)
            .cloned()
            .expect("the passkey dialog is open")
    })
}

fn passkey_dialog_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    passkey_form(view, visual).read_with(visual, |form, _| form.error().map(str::to_owned))
}

/// Opens the form from Settings and types the three entries into it, without submitting.
fn fill_passkey_dialog(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    current: &str,
    new: &str,
    confirmation: &str,
) {
    open_settings_at(visual, Section::DataSecurity);
    click(visual, OPEN_PASSKEY_DIALOG_SELECTOR);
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

/// Presses "Change passkey" and waits until the dialog has closed or refused.
fn submit_passkey_dialog(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    let form = passkey_form(view, visual);
    click(visual, CHANGE_PASSKEY_SELECTOR);
    wait_until(visual, |visual| {
        view.read_with(visual, |view, cx| view.passkey_dialog(cx).is_none())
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
    new_blank_chat(&view, &mut visual);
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
        view.read_with(visual, |view, cx| view.passkey_dialog(cx).is_none())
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

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual), "Settings closes");
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    paste_into_composer(&mut visual, "/macro ");
    assert_eq!(
        drawer_rows(&view, &visual, "Macros").len(),
        1,
        "the Macros are read with the new passkey, and there are none but the offer of one"
    );
    close_app(window, view, visual, cx);

    let (view, mut visual) = relaunch(cx);
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    let error = unlock_error(&view, &visual).expect("the old passkey is refused");
    assert!(error.starts_with(WRONG_PASSKEY_MESSAGE), "{error}");
    unlock_with_typed_passkey(&view, &mut visual, NEW_PASSKEY);
    wait_for_layout(&view, &mut visual);
    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
}

#[gpui::test]
async fn a_passkey_change_after_a_damaged_full_backup_goes_through_and_says_so(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    let old = view.read_with(&visual, |view, _| view.keys().cloned().expect("unlocked"));
    let data_dir = adamantine_config::data_dir();
    back_up_now(&data_dir, Some(&old), &BackupConfig::default()).expect("a point is taken");
    damage_the_newest_point();

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert_toast_text(
        &feedback,
        "The passkey is changed. Use the new one to unlock next time. A new full backup was \
         taken, because the last one cannot be read. Check backups shows which points are lost.",
    );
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

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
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
        view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()),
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
    new_blank_chat(&view, &mut visual);
    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);
    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    keys(&mut visual, "escape");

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
    let change = bounds_of(&mut visual, CHANGE_PASSKEY_SELECTOR);
    submit_passkey_dialog(&view, &mut visual);
    assert_eq!(bounds_of(&mut visual, CHANGE_PASSKEY_SELECTOR), change);
    assert_eq!(
        passkey_dialog_error(&view, &visual).as_deref(),
        Some("The current passkey is wrong")
    );
    assert!(dialog_open(&mut visual), "the dialog stays open");
    assert!(rendered(&mut visual, PASSKEY_DIALOG_ERROR_SELECTOR).is_some());

    // Only the current passkey was emptied, and it has the focus.
    type_into_focus(&mut visual, PASSKEY);
    let form = passkey_form(&view, &visual);
    let handle = form.read_with(&visual, |form, cx| form.confirmation_focus(cx));
    visual.update(|window, cx| window.focus(&handle, cx));
    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "different");
    assert_eq!(
        passkey_dialog_error(&view, &visual),
        None,
        "the refusal goes once a correction is typed"
    );
    assert_eq!(bounds_of(&mut visual, CHANGE_PASSKEY_SELECTOR), change);
    click(&mut visual, CHANGE_PASSKEY_SELECTOR);
    wait_until(&mut visual, |visual| {
        passkey_dialog_error(&view, visual).as_deref() == Some("The passkeys do not match")
    });

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    click(&mut visual, CANCEL_PASSKEY_SELECTOR);
    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual), "Settings closes");
    drop(visual);
    drop(view);
    cx.update(|_| ());
    assert!(
        adamantine_app::data_dir::unlock(&adamantine_config::data_dir(), passkey(PASSKEY)).is_ok(),
        "the old passkey still unlocks"
    );
}

#[gpui::test]
async fn after_a_wrong_current_passkey_only_that_one_is_typed_again(cx: &mut TestAppContext) {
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

    type_into_focus(&mut visual, PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert!(
        view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()),
        "the new passkey and its confirmation were kept"
    );
    drop(visual);
    drop(view);
    cx.update(|_| ());
    assert!(
        adamantine_app::data_dir::unlock(&adamantine_config::data_dir(), passkey(NEW_PASSKEY))
            .is_ok(),
        "the new passkey unlocks"
    );
}

#[gpui::test]
async fn the_prompt_is_counted_again_after_a_refused_passkey_change(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    new_blank_chat(&view, &mut visual);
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
    wait_for_layout(&view, &mut visual);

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
async fn changing_the_passkey_removes_the_os_sign_in_gate_with_the_entry(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    let keys = view
        .read_with(&visual, |view, _| view.keys().cloned())
        .expect("the directory is unlocked");
    remembered_device::remember_directory(
        store.as_ref(),
        &adamantine_config::data_dir(),
        &keys,
        Gate::Gated,
    )
    .expect("the entry is gated");

    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);
    assert!(!remembered_entry_exists(&store));
    close_app(window, view, visual, cx);

    let passing = Arc::new(ScriptedAuthenticator::passing());
    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, passing.clone(), None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(passing.checks(), 0, "no gate is left to check");
}

#[gpui::test]
async fn keys_the_keyring_takes_after_the_passkey_changed_are_not_remembered(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (store, unlock_keyring) = LockedStore::new();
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
    click(&mut visual, REMEMBER_SELECTOR);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    wait_until(&mut visual, |_| store.has_asked());
    fill_passkey_dialog(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);
    keys(&mut visual, "escape");

    unlock_keyring.send(()).expect("the store is waiting");
    let refusal = FeedbackText::Toast("Could not remember this device".into());
    wait_until(&mut visual, |_| feedback.borrow().contains(&refusal));

    assert_eq!(
        store.get(&remembered_account()).expect("the store answers"),
        None
    );
    assert!(!saved_config().unlock.remember_device);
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

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    assert_eq!(toast_count(&mut visual), 1, "the user is told");
    assert_toast_text(
        &feedback,
        "The passkey is changed. Use the new one to unlock next time.",
    );
    assert_eq!(rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR), None);
    assert_eq!(store.calls.load(Ordering::SeqCst), 0);
}

#[gpui::test]
async fn changing_the_passkey_backs_up_with_the_retention_number_still_being_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click_in_settings(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_for_restore(&view, &mut visual);
    type_a_rebase_ceiling_of_zero_without_leaving(&mut visual);

    click_in_settings(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    submit_passkey_dialog(&view, &mut visual);

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    assert_eq!(saved_config().backup.rebase_hard_ceiling, 0);
    assert_eq!(
        indexed_point_types_newest_first(),
        [BackupType::Base, BackupType::Base]
    );
}

/// The three inputs of the open form, taken from the window as each gets the focus. The window
/// holds the last one focused, so it can outlive the form. The focus is left on the first.
fn passkey_inputs(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) -> [Entity<InputState>; 3] {
    let form = passkey_form(view, visual);
    let [current, new, confirmation] = form.read_with(visual, |form, cx| {
        [
            form.current_focus(cx),
            form.new_focus(cx),
            form.confirmation_focus(cx),
        ]
    });
    let inputs = [confirmation, new, current].map(|handle| {
        visual.update(|window, cx| window.focus(&handle, cx));
        visual.run_until_parked();
        match visual.update(|window, cx| window.focused_input(cx)) {
            Some(AnyInputState::Input(input)) => input,
            _ => panic!("a passkey field has the focus"),
        }
    });
    let [confirmation, new, current] = inputs;
    [current, new, confirmation]
}

fn typed(inputs: &[Entity<InputState>; 3], visual: &VisualTestContext) -> [String; 3] {
    inputs
        .each_ref()
        .map(|input| input.read_with(visual, |input, _| input.text().to_string()))
}

const EMPTIED: [&str; 3] = ["", "", ""];

#[gpui::test]
async fn a_changed_passkey_is_left_in_no_input(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);
    let inputs = passkey_inputs(&view, &mut visual);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);

    submit_passkey_dialog(&view, &mut visual);

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    assert_eq!(typed(&inputs, &visual), EMPTIED);
}

#[gpui::test]
async fn a_cancelled_passkey_change_leaves_nothing_typed_in_an_input(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);
    let inputs = passkey_inputs(&view, &mut visual);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);
    assert_eq!(typed(&inputs, &visual), [PASSKEY, NEW_PASSKEY, NEW_PASSKEY]);

    click(&mut visual, CANCEL_PASSKEY_SELECTOR);

    assert_eq!(typed(&inputs, &visual), EMPTIED);
}

#[gpui::test]
async fn closing_settings_over_the_passkey_form_leaves_nothing_typed_in_an_input(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_passkey_form_in_settings(cx);
    let inputs = passkey_inputs(&view, &mut visual);
    type_passkey_entries(&view, &mut visual, PASSKEY, NEW_PASSKEY, NEW_PASSKEY);

    click(&mut visual, CLOSE_SELECTOR);

    assert!(!dialog_open(&mut visual));
    assert_eq!(typed(&inputs, &visual), EMPTIED);
}
