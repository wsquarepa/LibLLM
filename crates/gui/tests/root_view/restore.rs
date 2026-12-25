//! Restoring a backup point, and replacing the database from a file, from Settings'
//! Data & security section.

use std::cell::RefCell;
#[cfg(unix)]
use std::ops::ControlFlow;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::backup_points::back_up_now;
use adamantine_app::data_dir::{read_salt, set_up_passkey};
use adamantine_app::data_operation::DataOperation;
use adamantine_app::display::DisplaySettings;
use adamantine_app::remembered_device::CredentialStore;
use adamantine_app::sessions_store::{self};
use adamantine_app::settings::NumberSetting;
use adamantine_core::config::BackupConfig;
#[cfg(unix)]
use adamantine_core::config::Config;
use adamantine_gui::app_view::{AppView, FEEDBACK_DETAILS_SELECTOR, FeedbackText};
#[cfg(unix)]
use adamantine_gui::app_view::{
    FEEDBACK_REPORT_SELECTOR, LOAN_PROGRESS_SELECTOR, TOGGLE_SIDEBAR_KEYS,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_ERROR_SELECTOR, CONFIRM_PASSKEY_SELECTOR,
};
use adamantine_gui::launch::{self, Startup, Target};
#[cfg(unix)]
use adamantine_gui::settings_modal::SEARCH_SELECTOR;
use adamantine_gui::settings_modal::{
    BACKUPS_ENABLED_SELECTOR, CLOSE_SELECTOR, NOTICE_SELECTOR, Row, section_selector,
    settings_row_selector, settings_status_selector,
};
use adamantine_gui::settings_modal::{
    OPEN_PASSKEY_DIALOG_SELECTOR, REPLACE_DATABASE_SELECTOR, Section, SettingsEvent,
    backup_point_date_selector, backup_point_selector, backup_point_status_selector,
    check_with_passkey_selector, number_selector, restore_selector,
};
#[cfg(unix)]
use adamantine_gui::sidebar::row_selector;
#[cfg(unix)]
use adamantine_gui::startup::answer_quit_signal;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_storage::db::migrations::rewind::{rewind_schema, stamp_newer_schema};
use adamantine_storage::db::{CURRENT_VERSION, Database};
#[cfg(unix)]
use gpui::Modifiers;
use gpui::{Entity, Pixels, Size, TestAppContext, VisualTestContext, px, size};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::message_edits::edit_row;
use crate::reply_failures::refuse_replies;
use crate::support::*;

const RESTORE_QUESTION: &str = "Restore backup point";
const DISCARD_QUESTION: &str = "Discard newer data";
const RESTORED: &str = "The backup point is restored. The replaced data is kept as a safety copy.";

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

/// Waits until a confirmed restore asks about the newer data it would discard.
fn wait_for_discard_question(visual: &mut VisualTestContext, shown: &RefCell<Vec<FeedbackText>>) {
    wait_until(visual, |visual| {
        last_question(shown).0 == DISCARD_QUESTION
            && rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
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

pub(crate) fn safety_copies() -> usize {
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
    db.insert_session(&id, &adamantine_core::session::Session::default(), None)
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

    let asked = Rc::new(RefCell::new(None));
    let seen = asked.clone();
    let settings = settings_modal(&view, &visual);
    visual.update(|_, cx| {
        cx.subscribe(&settings, move |_, event, _| {
            if let SettingsEvent::Restore(point) = event {
                *seen.borrow_mut() = Some(point.id.clone());
            }
        })
        .detach();
    });

    keys(&mut visual, "down down down up");
    keys(&mut visual, "shift-f10");
    // A backup ends, and the list is read again with the new point on top.
    start_back_up_now(&view, &mut visual);
    show_listed_points(&view, &mut visual, 4);
    choose_from_menu(&mut visual, 1);

    assert_eq!(asked.borrow().as_ref(), Some(&points[1]));
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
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
    let taken = settings_modal(&view, &visual).read_with(&visual, |settings, _| {
        let listed = settings.backup_points().and_then(|read| read.as_ref().ok());
        listed.expect("listed")[0].when_label()
    });
    assert_eq!(
        body,
        format!(
            "Restore your data from {taken}? Your current data is replaced and kept as a safety \
             copy until the next restore."
        )
    );
    assert_eq!(rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR), None);
    activate_focused(&mut visual);
    assert_eq!(
        rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
        None,
        "Cancel has the focus"
    );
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
    assert_eq!(restore_result(&view, &visual).as_deref(), Some(RESTORED));
    assert_eq!(indexed_points_newest_first(), [point]);
}

#[gpui::test]
async fn after_a_restore_that_removes_sessions_none_is_open_and_their_messages_are_not_lost(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (startup, point, kept, later) = directory_with_a_session_after_its_backup();
    let last = store_session("last");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &later);
    type_message(&mut visual, "Elsewhere");
    click_row(&mut visual, &last);
    type_message(&mut visual, "In the open one");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(sidebar_session_ids(&view, &visual), [kept]);
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(composer_text(&view, &visual), "In the open one");
    press(&mut visual, "escape");
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &feedback,
        "A message was not sent",
        &["\u{201c}later\u{201d}", "Elsewhere"],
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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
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
    let collapsed = view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx));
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
        view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)),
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
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    assert!(!visual.simulate_close(), "the window waits for the backup");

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
    old.insert_session(&id, &adamantine_core::session::Session::default(), None)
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

#[gpui::test]
async fn a_backup_points_row_shows_its_key_whole_in_every_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, archived) = open_with_an_archived_session_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual) == Some(2)
    });

    for (window, lines) in [
        (size(px(1200.), px(800.)), 1),
        (size(px(480.), px(360.)), 2),
    ] {
        visual.simulate_resize(window);
        visual.run_until_parked();

        let row = bounds_of(&mut visual, leak(backup_point_selector(&archived)));
        let date = bounds_of(&mut visual, leak(backup_point_date_selector(&archived)));
        let status = bounds_of(&mut visual, leak(backup_point_status_selector(&archived)));

        for button in [restore_selector, check_with_passkey_selector] {
            let button = bounds_of(&mut visual, leak(button(&archived)));
            assert!(button.bottom() <= row.bottom(), "{button:?} in {row:?}");
            assert!(!button.intersects(&status), "{button:?} on {status:?}");
            let below = button.top() >= date.bottom();
            assert_eq!(below, lines == 2, "{button:?} beside {date:?}");
        }
    }
}

#[gpui::test]
async fn restoring_an_archived_point_asks_for_its_passkey_and_keeps_the_current_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, archived) = open_with_an_archived_session_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);

    // The row's context menu offers Restore… last.
    let row =
        rendered(&mut visual, leak(backup_point_selector(&archived))).expect("the row is drawn");
    right_click_at(&mut visual, row.center());
    choose_from_menu(&mut visual, 2);
    assert!(
        last_question(&shown)
            .1
            .contains("Enter the passkey this backup was made with.")
    );

    submit_passkey_question(&mut visual);
    assert_eq!(
        question_error(&shown).as_deref(),
        Some("Enter the passkey this backup was made with.")
    );

    click(&mut visual, CONFIRM_PASSKEY_SELECTOR);
    type_into_focus(&mut visual, "not the passkey");
    submit_passkey_question(&mut visual);
    assert_eq!(
        question_error(&shown).as_deref(),
        Some("That passkey does not open this backup.")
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

    assert!(rendered(&mut visual, CONFIRM_ERROR_SELECTOR).is_some());
    let accept = bounds_of(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    click(&mut visual, CONFIRM_PASSKEY_SELECTOR);
    keys(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    assert_eq!(
        rendered(&mut visual, CONFIRM_ERROR_SELECTOR),
        None,
        "the refusal goes once a correction is typed"
    );
    assert_eq!(bounds_of(&mut visual, CONFIRM_ACCEPT_SELECTOR), accept);
    submit_passkey_question(&mut visual);
    wait_for_restore(&view, &mut visual);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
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
pub(crate) fn rewind_to_before_the_preset_import() {
    let connection = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens");
    rewind_schema(&connection, 15).expect("rewound");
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
            "INSERT INTO context_presets (id, name, name_key, story_string)
             VALUES (?1, 'Mine', 'mine', 'story')",
            [Uuid::new_v4().to_string()],
        )
        .expect("a context preset of the user's is stored");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_discard_question(&mut visual, &shown);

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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_discard_question(&mut visual, &shown);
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
    assert_eq!(restore_result(&view, &visual).as_deref(), Some(RESTORED));
}

#[gpui::test]
async fn a_backup_from_a_newer_build_is_refused_inline_and_the_database_stays_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let database = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("database opens");
    stamp_newer_schema(&database).expect("the newer version is stored");
    take_points(1);
    rewind_schema(&database, CURRENT_VERSION).expect("the newer version is removed");
    drop(database);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let message = restore_result(&view, &visual).expect("the row says why");
    assert!(
        message.contains("update the app to restore it"),
        "{message}"
    );
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(safety_copies(), 0);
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

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        restore_result(&view, &visual).as_deref(),
        Some("The restore did not run: Wait for the index rebuild to finish, then try again.")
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

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        restore_result(&view, &visual).as_deref(),
        Some(
            "The restore did not run: Wait for the reply to finish before restoring a backup point."
        )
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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_discard_question(&mut visual, &shown);

    let (title, body) = last_question(&shown);
    assert_eq!(title, DISCARD_QUESTION);
    assert!(body.contains("could not be read to count them"), "{body}");
    assert_eq!(safety_copies(), 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(safety_copies(), 1);
    assert_eq!(schema_version(), current);
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(restore_result(&view, &visual).as_deref(), Some(RESTORED));
}

#[gpui::test]
async fn a_restore_confirmed_after_another_operation_began_is_refused_both_times(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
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
            "INSERT INTO context_presets (id, name, name_key, story_string)
             VALUES (?1, 'Mine', 'mine', 'story')",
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
    let refused = "Wait for the index rebuild to finish, then try again.";

    click(&mut visual, leak(restore_selector(&point)));
    let rebuilding = begin_rebuild(&visual);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(question_error(&shown).as_deref(), Some(refused));
    drop(rebuilding);

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_discard_question(&mut visual, &shown);
    let rebuilding = begin_rebuild(&visual);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        restore_result(&view, &visual).as_deref(),
        Some(format!("The restore did not run: {refused}").as_str())
    );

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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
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
async fn an_open_edit_holds_back_a_restore_and_a_database_replace_and_an_unsaved_reply_does_not(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Half a");
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &FOUR_MESSAGES);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    refuse_replies();
    send_message(&view, &mut visual, "Hello");
    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    edit_row(&mut visual, 1, ", edited");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        restore_result(&view, &visual).as_deref(),
        Some("The restore did not run: Save or cancel the open edit first.")
    );
    click_in_settings(&mut visual, REPLACE_DATABASE_SELECTOR);
    assert!(!visual.did_prompt_for_paths(), "no file is asked for");
    assert_eq!(
        replace_result(&view, &visual).as_deref(),
        Some("Save or cancel the open edit first.")
    );

    keys(&mut visual, "escape");
    focus_message(&mut visual, 1);
    keys(&mut visual, "e escape");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    click(&mut visual, leak(restore_selector(&point)));
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_file_dialog_that_fails_says_so_in_settings_and_a_cancelled_one_says_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REPLACE_DATABASE_SELECTOR);
    visual.simulate_path_prompt_response(|_| None);
    settle_stored_work(&mut visual);
    assert_eq!(replace_result(&view, &visual), None);

    click(&mut visual, REPLACE_DATABASE_SELECTOR);
    fail_path_prompt(&mut visual);
    wait_until(&mut visual, |visual| {
        replace_result(&view, visual).is_some()
    });
    let error = replace_result(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("The file dialog did not open: "),
        "{error}"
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
    new_blank_chat(&view, &mut visual);
    type_message(&mut visual, "Tell me a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REPLACE_DATABASE_SELECTOR);
    assert!(!visual.did_prompt_for_paths(), "no file is asked for");
    assert_eq!(
        replace_result(&view, &visual).as_deref(),
        Some("Wait for the reply to finish before replacing the database.")
    );

    click_in_settings(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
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
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_verify_result(&view, &mut visual);
    unchanged("checking the chain");

    keys(&mut visual, "escape");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);
    click_in_settings(&mut visual, leak(restore_selector(&archived)));
    click(&mut visual, CONFIRM_PASSKEY_SELECTOR);
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    submit_passkey_question(&mut visual);
    wait_for_restore(&view, &mut visual);
    assert_eq!(open_session_names(&view, &visual), ["From the old passkey"]);
    unchanged("restoring the chain");
}

const REPLACE_QUESTION: &str = "Replace database";
const REPLACED: &str =
    "The database is replaced. A backup point of the data it replaced was taken first.";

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
        .insert_session(&id, &adamantine_core::session::Session::default(), None)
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
    assert_eq!(
        body,
        format!(
            "Replace your data with the copy in {}? A backup point of your current data is \
             taken first.",
            copy.display()
        )
    );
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
    let name: String = point
        .open()
        .and_then(|backup| {
            backup.query_row("SELECT custom_name FROM sessions", [], |row| row.get(0))
        })
        .expect("the point holds one named session");
    assert_eq!(name, "Before");
    assert_eq!(replace_result(&view, &visual).as_deref(), Some(REPLACED));
    wait_until(&mut visual, |visual| {
        listed_points(&view, visual).len() == 1
    });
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

    keys(&mut visual, "escape");
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(
        sidebar_error(&view, &visual),
        Some(error),
        "Settings clears only what it said itself"
    );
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
        replace_result(&view, visual).is_some()
    });

    let error = replace_result(&view, &visual).expect("the refusal is shown");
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
async fn the_header_message_fits_beside_the_close_button_and_goes_with_the_section(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is damaged");
    click_in_settings(&mut visual, BACKUPS_ENABLED_SELECTOR);
    assert!(settings_error(&view, &visual).is_some());

    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    // The line learns that it is cut while it is drawn, and shows Details on the next frame.
    draw_next_frame(&mut visual);

    let notice = bounds_of(&mut visual, NOTICE_SELECTOR);
    let details = bounds_of(&mut visual, leak(format!("{NOTICE_SELECTOR}-details")));
    let close = bounds_of(&mut visual, CLOSE_SELECTOR);
    assert!(details.size.width > px(0.), "{details:?}");
    assert!(details.right() <= notice.right(), "{details:?} {notice:?}");
    assert!(notice.right() <= close.left(), "{notice:?} {close:?}");

    click(&mut visual, section_selector(Section::Appearance));

    assert_eq!(settings_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, NOTICE_SELECTOR), None);
}

/// Refuses a copy of another schema version in a window of `window`, and checks that what the
/// "Replace database" row then says moves no row.
fn a_refused_copy_moves_no_row(cx: &mut TestAppContext, window: Size<Pixels>) {
    let _data_dir = isolated_data_dir();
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
    visual.simulate_resize(window);
    open_settings_at(&mut visual, Section::DataSecurity);
    scroll_settings_to(&mut visual, REPLACE_DATABASE_SELECTOR);
    let rows = |visual: &mut VisualTestContext| {
        [Row::RebuildIndex, Row::ReplaceDatabase, Row::ExportDatabase]
            .map(|row| bounds_of(visual, leak(settings_row_selector(row))))
    };
    let before = rows(&mut visual);

    choose_replacement_file(&mut visual, &copy);
    wait_until(&mut visual, |visual| {
        replace_result(&view, visual).is_some()
    });
    draw_next_frame(&mut visual);

    let said = leak(settings_status_selector(Row::ReplaceDatabase));
    assert!(rendered(&mut visual, said).is_some());
    assert_eq!(rendered(&mut visual, NOTICE_SELECTOR), None);
    assert_eq!(rows(&mut visual), before);
}

#[gpui::test]
async fn a_refused_copy_is_said_in_its_row_and_moves_no_row(cx: &mut TestAppContext) {
    a_refused_copy_moves_no_row(cx, size(px(1200.), px(800.)));
}

#[gpui::test]
async fn a_refused_copy_moves_no_row_at_the_smallest_window(cx: &mut TestAppContext) {
    a_refused_copy_moves_no_row(cx, size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
}

#[gpui::test]
async fn a_file_that_cannot_replace_the_database_is_said_to_be_what_it_is(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("kept", 1)]);
    let (files, paths) = files_on_disk(&[("notes.md", "some notes, which are no database ")]);
    // As the safety copy of an encrypted directory is.
    let encrypted = files.path().join("encrypted.db");
    rusqlite::Connection::open(&encrypted)
        .expect("the copy is created")
        .execute_batch("PRAGMA key = 'secret'; CREATE TABLE t (v TEXT);")
        .expect("the copy is written");
    let foreign = files.path().join("foreign.db");
    rusqlite::Connection::open(&foreign)
        .expect("the database is created")
        .execute_batch("CREATE TABLE t (v TEXT);")
        .expect("the database is written");
    let missing = files.path().join("missing.db");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    let unopened = "That file is encrypted, or is not an Adamantine database";
    for (path, summary) in [
        (&encrypted, unopened),
        (
            &foreign,
            "That file is not a copy of an Adamantine database",
        ),
        (&paths[0], unopened),
        (&missing, "That file could not be read"),
    ] {
        choose_replacement_file(&mut visual, path);
        let named = path.display().to_string();
        wait_until(&mut visual, |visual| {
            replace_result(&view, visual).is_some_and(|said| said.contains(&named))
        });
        let said = replace_result(&view, &visual).expect("the refusal is shown");
        let (first, _) = said.split_once('\n').expect("the reason is under Details");
        assert_eq!(first, summary, "{named}");
    }
}

#[gpui::test]
async fn a_restore_from_a_damaged_file_says_so_before_its_path(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let point = indexed_points_newest_first().remove(0);
    let file = point_file(0);
    let mut sealed = std::fs::read(&file).expect("the backup file reads");
    // The key still opens from the file's start, so only its content no longer does.
    *sealed.last_mut().expect("the file is not empty") ^= 1;
    std::fs::write(&file, sealed).expect("the backup file is damaged");
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);

    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let said = restore_result(&view, &visual).expect("the failure is shown");
    let (first, rest) = said.split_once('\n').expect("the reason is under Details");
    assert_eq!(first, "The restore did not run: a backup file is damaged");
    assert!(rest.contains(&file.display().to_string()), "{rest}");
}

/// Restores the oldest of six points from the bottom of the page in the smallest window, where the
/// backup points' heading is scrolled out above, and gives what the restore said once it ended,
/// after checking that this is in view.
fn said_of_a_restore_from_far_down_the_list(cx: &mut TestAppContext, damage: bool) -> String {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(6);
    let oldest = indexed_points_newest_first()
        .pop()
        .expect("six points are indexed");
    let file = point_file(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 6);
    if damage {
        std::fs::remove_file(file).expect("the backup file is removed");
    }
    scroll_settings_to(&mut visual, leak(restore_selector(&oldest)));
    assert!(
        !in_settings_view(&mut visual, "settings-heading-Backup points"),
        "the heading is scrolled out"
    );

    click(&mut visual, leak(restore_selector(&oldest)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);
    draw_next_frame(&mut visual);

    let said = leak(settings_status_selector(Row::BackupPoints));
    assert!(
        in_settings_view(&mut visual, said),
        "the outcome is in view"
    );
    restore_result(&view, &visual).expect("the restore said how it ended")
}

#[gpui::test]
async fn a_failed_restore_from_far_down_the_list_is_scrolled_into_view(cx: &mut TestAppContext) {
    let said = said_of_a_restore_from_far_down_the_list(cx, true);

    assert!(said.starts_with("The restore did not run: "), "{said}");
}

#[gpui::test]
async fn a_restore_from_far_down_the_list_says_in_view_that_it_is_done(cx: &mut TestAppContext) {
    assert_eq!(
        said_of_a_restore_from_far_down_the_list(cx, false),
        RESTORED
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

    let error = replace_result(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("The database was not replaced: the mandatory backup failed: "),
        "{error}"
    );
    let names: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["kept"]);
    assert_eq!(open_session_names(&view, &visual), ["kept"]);
}

#[gpui::test]
async fn asking_to_restore_saves_a_retention_number_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _ids) = seeded_startup(&[("only", 1)]);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_points(&view, visual).len() == 1
    });
    type_without_leaving(
        &mut visual,
        number_selector(NumberSetting::KeepAllDays),
        "3",
    );

    click_in_settings(&mut visual, leak(restore_selector(&point)));

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(saved_config().backup.keep_all_days, 3);
}
