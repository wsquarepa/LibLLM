//! Verifying backup points from Settings.

use std::time::Duration;

use adamantine_app::backup_points::back_up_now;
use adamantine_app::backup_verify::VerifyScope;
use adamantine_app::data_dir::{read_salt, set_up_passkey};
use adamantine_app::settings::NumberSetting;
use adamantine_core::config::BackupConfig;
use adamantine_gui::app_view::{
    AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR, FeedbackText,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR, CONFIRM_PASSKEY_SELECTOR,
};
use adamantine_gui::launch::{self, Target};
#[cfg(unix)]
use adamantine_gui::settings_modal::{
    CANCEL_OPERATION_SELECTOR, OPEN_PASSKEY_DIALOG_SELECTOR, settings_status_selector,
};
use adamantine_gui::settings_modal::{
    FULL_CHECK_SELECTOR, Row, SETTINGS_SELECTOR, Section, SettingsEvent, VERIFY_SELECTOR,
    backup_point_selector, check_with_passkey_selector, number_selector,
    settings_status_details_selector,
};
use adamantine_gui::sidebar::SETTINGS_SPINNER_SELECTOR;
#[cfg(unix)]
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{Entity, TestAppContext, VisualTestContext};
#[cfg(unix)]
use gpui::{px, size};

use crate::support::*;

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

/// An encrypted directory unlocked with [`PASSKEY`] holding one point under it and, made earlier
/// with the directory's salt as a passkey change leaves it, a chain of a base and a diff under
/// [`ARCHIVED_PASSKEY`]. Returns the ids of the archived base and diff and the current point.
pub(crate) fn open_with_an_archived_chain(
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

    hover(&mut visual, FULL_CHECK_SELECTOR);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    let help = "A full check also rebuilds every backup point, except those made under an earlier \
                passkey";
    assert!(
        rendered(&mut visual, help).is_some(),
        "the option says what it adds"
    );
    click(&mut visual, FULL_CHECK_SELECTOR);
    click(&mut visual, VERIFY_SELECTOR);

    let result = wait_for_verify_result(&view, &mut visual);
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(lines.len(), 2, "{result}");
    assert_eq!(lines[0], "Checked 3 backup points. No errors found.");
    assert!(lines[1].starts_with("Backup from "), "{result}");
    assert!(lines[1].contains("Earlier passkey ("), "{result}");
    assert!(
        lines[1].ends_with(": not checked in full, which needs the passkey it was made with"),
        "{result}"
    );
    assert_eq!(
        rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR),
        None,
        "a full check asks for no passkey"
    );
}

#[gpui::test]
async fn check_with_its_passkey_replays_one_archived_chain_and_refuses_a_wrong_passkey(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, [base, diff, current]) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 3);
    assert!(rendered(&mut visual, leak(check_with_passkey_selector(&base))).is_some());
    assert_eq!(
        rendered(&mut visual, leak(check_with_passkey_selector(&current))),
        None,
        "a current point has nothing to check with a passkey"
    );

    // The row's context menu offers it too, before Restore….
    let row = rendered(&mut visual, leak(backup_point_selector(&diff))).expect("the row is drawn");
    right_click_at(&mut visual, row.center());
    choose_from_menu(&mut visual, 1);
    assert!(rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR).is_some());
    click(&mut visual, CONFIRM_CANCEL_SELECTOR);
    assert_eq!(rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR), None);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());

    let log = tempfile::NamedTempFile::new().expect("a file for the log");
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(std::sync::Mutex::new(log.reopen().expect("the log opens")))
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);
    click(&mut visual, leak(check_with_passkey_selector(&diff)));
    type_into_focus(&mut visual, "not the passkey");
    submit_passkey_question(&mut visual);
    assert_eq!(
        question_error(&shown).as_deref(),
        Some("That passkey does not open this backup.")
    );
    assert_eq!(verify_result(&view, &visual), None);

    keys(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(
        wait_for_verify_result(&view, &mut visual),
        "Checked 2 backup points. No errors found."
    );
    assert_eq!(rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR), None);
    let config = std::fs::read_to_string(adamantine_config::config_path()).unwrap_or_default();
    let logged = std::fs::read_to_string(log.path()).expect("the log reads");
    assert!(logged.contains("app_view.chain_passkey"), "{logged}");
    let said = format!("{:?}", shown.borrow());
    for typed in ["not the passkey", ARCHIVED_PASSKEY] {
        for kept in [&config, &logged, &said] {
            assert!(!kept.contains(typed), "{kept}");
        }
    }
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
    assert!(
        rendered(
            &mut visual,
            leak(settings_status_selector(Row::ReplaceDatabase))
        )
        .is_some(),
        "the greyed Replace says what it waits for"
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
async fn a_check_that_ends_while_its_row_is_scrolled_out_brings_the_row_into_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(6);
    let oldest = indexed_points_newest_first()
        .pop()
        .expect("six points are indexed");
    let mut held = HeldFile::new(point_file(0));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    open_settings_at(&mut visual, Section::DataSecurity);
    click_in_settings(&mut visual, VERIFY_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).is_some()
    });
    wait_until(&mut visual, |visual| {
        rendered(visual, leak(backup_point_selector(&oldest))).is_some()
    });
    scroll_settings_to(&mut visual, leak(backup_point_selector(&oldest)));
    let said = leak(settings_status_selector(Row::Verify));
    assert!(
        !in_settings_view(&mut visual, said),
        "the row is scrolled out"
    );

    held.release();
    wait_for_verify_result(&view, &mut visual);
    draw_next_frame(&mut visual);

    assert!(
        in_settings_view(&mut visual, said),
        "the outcome is in view"
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_check_that_ends_behind_the_passkey_form_is_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let dir = adamantine_config::data_dir();
    let (database, keys) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    drop(database);
    back_up_now(&dir, Some(&keys), &BackupConfig::default()).expect("a point is taken");
    let mut held = HeldFile::new(point_file(0));
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click_in_settings(&mut visual, VERIFY_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).is_some()
    });
    click_in_settings(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    assert_eq!(*shown.borrow(), []);

    held.release();
    wait_for_verify_result(&view, &mut visual);

    assert_eq!(shown.borrow().len(), 1, "{:?}", shown.borrow());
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
    import_persona(&stored_database(), "Alice", "newer than every point");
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
    wait_seconds(&visual, 20);
    assert_eq!(toast_count(&mut visual), 1, "a partial check is a warning");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &shown,
        "The backup check finished",
        &["not checked in full, which needs the passkey it was made with"],
    );
}

#[gpui::test]
async fn an_accepted_passkey_closes_its_form_and_not_a_dialog_opened_over_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, [_, diff, _]) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 3);
    click(&mut visual, leak(check_with_passkey_selector(&diff)));
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);

    // Both happen before the derived keys can reach the foreground.
    click_without_running_tasks(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    open_dialog_on_top(&mut visual);
    wait_for_verify_result(&view, &mut visual);

    assert!(rendered(&mut visual, OPENED_SINCE_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR), None);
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
    type_into_focus(&mut visual, ARCHIVED_PASSKEY);

    // The window is asked to close before the derived keys can reach the foreground.
    click_without_running_tasks(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert!(!visual.simulate_close(), "the window waits for the backup");

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        question_error(&shown).as_deref(),
        Some("The window is closing, so the backup was not checked.")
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

#[gpui::test]
async fn check_with_its_passkey_saves_a_retention_number_still_being_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, [_base, diff, _current]) = open_with_an_archived_chain(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_points(&view, visual).len() == 3
    });
    type_without_leaving(
        &mut visual,
        number_selector(NumberSetting::KeepAllDays),
        "3",
    );

    click_in_settings(&mut visual, leak(check_with_passkey_selector(&diff)));

    assert!(rendered(&mut visual, CONFIRM_PASSKEY_SELECTOR).is_some());
    assert_eq!(saved_config().backup.keep_all_days, 3);
}

#[gpui::test]
async fn a_report_of_several_lines_keeps_the_row_height_and_is_read_under_details(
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
    std::fs::write(point_file(1), b"damaged").expect("the file is damaged");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running())
            .is_none()
    });
    let idle = operation_row_bounds(&mut visual);

    click(&mut visual, VERIFY_SELECTOR);
    let result = wait_for_verify_result(&view, &mut visual);

    assert_eq!(result.lines().count(), 2, "{result}");
    assert_eq!(operation_row_bounds(&mut visual), idle);
    click(
        &mut visual,
        leak(settings_status_details_selector(Row::Verify)),
    );
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&shown, "Check backups", &[&result]);
}

#[cfg(unix)]
#[gpui::test]
async fn cancel_stands_exactly_where_verify_stood(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    back_up_now(
        &adamantine_config::data_dir(),
        None,
        &BackupConfig::default(),
    )
    .expect("a point is taken");
    let mut held = HeldFile::new(point_file(0));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running())
            .is_none()
    });
    let verify = bounds_of(&mut visual, VERIFY_SELECTOR);
    let full_check = bounds_of(&mut visual, FULL_CHECK_SELECTOR);

    click(&mut visual, VERIFY_SELECTOR);
    wait_until(&mut visual, |visual| {
        operation_progress(&view, visual).is_some()
    });

    assert_eq!(bounds_of(&mut visual, CANCEL_OPERATION_SELECTOR), verify);
    assert_eq!(bounds_of(&mut visual, FULL_CHECK_SELECTOR), full_check);
    held.release();
    wait_for_verify_result(&view, &mut visual);
}
