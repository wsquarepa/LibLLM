//! Export database in Settings › Data & security: the save dialog, the confirmation an
//! encrypted directory asks, the copy, Cancel, and where the outcome is shown.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adamantine_gui::app_view::{
    AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR, FEEDBACK_REVEAL_SELECTOR,
    FeedbackText,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::settings_modal::{
    CANCEL_OPERATION_SELECTOR, EXPORT_DATABASE_SELECTOR, Row, SEARCH_SELECTOR, Section,
    section_selector, settings_status_details_selector, settings_status_selector,
};
use adamantine_gui::sidebar::SETTINGS_SPINNER_SELECTOR;
use adamantine_storage::db::Database;
use adamantine_storage::db::export::hold::ExportHold;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::support::*;

const CONFIRMATION_TITLE: &str = "Export database";
const CANCELLED: &str = "The export was cancelled. No file was written.";

/// Opens Settings at Data & security once the backup index read it starts has ended, since the
/// row waits for any data operation.
fn open_data_security(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    open_settings_at(visual, Section::DataSecurity);
    wait_until(visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running())
            .is_none()
    });
}

/// Answers the save dialog Export database opens with `path` and returns the folder it opened in.
fn answer_save_dialog(visual: &mut VisualTestContext, path: &Path) -> PathBuf {
    wait_until(visual, |visual| visual.did_prompt_for_new_path());
    let opened_in = Rc::new(RefCell::new(PathBuf::new()));
    let seen = opened_in.clone();
    let chosen = path.to_path_buf();
    visual.simulate_new_path_selection(move |directory| {
        *seen.borrow_mut() = directory.to_path_buf();
        Some(chosen)
    });
    visual.run_until_parked();
    opened_in.take()
}

fn export_result(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings.result_text(Row::ExportDatabase).map(str::to_owned)
    })
}

fn wait_for_export_result(view: &Entity<AppView>, visual: &mut VisualTestContext) -> String {
    wait_until(visual, |visual| export_result(view, visual).is_some());
    export_result(view, visual).expect("the result is shown")
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("the folder reads")
        .map(|entry| entry.expect("the entry reads").path())
        .collect()
}

fn temp_file_of(destination: &Path) -> PathBuf {
    let mut path = destination.as_os_str().to_owned();
    path.push(".tmp");
    PathBuf::from(path)
}

/// The persona count of the plaintext copy at `path`, opened without a key.
fn personas_in_plaintext_copy(path: &Path) -> usize {
    Database::open_for_reading(path, None)
        .expect("the copy opens without a key")
        .list_personas()
        .expect("the personas read")
        .len()
}

fn personas_in_live_database(view: &Entity<AppView>, visual: &VisualTestContext) -> usize {
    let key = view.read_with(visual, |view, _| {
        view.keys().map(|keys| keys.db_key().clone())
    });
    let path = adamantine_config::data_dir().join("data.db");
    Database::open_for_reading(&path, key.as_ref())
        .expect("the live database opens with its own key")
        .list_personas()
        .expect("the personas read")
        .len()
}

#[gpui::test]
async fn an_unencrypted_directory_exports_without_asking_and_says_the_path_in_its_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let personas = personas_in_live_database(&view, &visual);
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    open_data_security(&view, &mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    let opened_in = answer_save_dialog(&mut visual, &destination);
    let result = wait_for_export_result(&view, &mut visual);

    assert_eq!(opened_in, dirs::home_dir().unwrap_or_default());
    assert!(
        !shown
            .borrow()
            .iter()
            .any(|text| matches!(text, FeedbackText::Question { .. })),
        "{:?}",
        shown.borrow()
    );
    assert_eq!(
        result,
        format!("Exported the database to {}", destination.display())
    );
    assert_eq!(toast_count(&mut visual), 0);
    assert_eq!(entries(out.path()), vec![destination.clone()]);
    assert_eq!(personas_in_plaintext_copy(&destination), personas);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn a_save_dialog_that_fails_says_so_in_the_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    wait_until(&mut visual, |visual| visual.did_prompt_for_new_path());
    fail_save_prompt(&mut visual);
    let result = wait_for_export_result(&view, &mut visual);

    assert!(
        result.contains("The save dialog did not open: "),
        "{result}"
    );
}

#[gpui::test]
async fn an_encrypted_directory_asks_first_with_cancel_focused_and_enter_does_not_export(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    let personas = personas_in_live_database(&view, &visual);
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    open_data_security(&view, &mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: CONFIRMATION_TITLE,
            body: format!(
                "Write a copy of your database to {}? The copy is not encrypted: anyone who \
                 can read the file can read all your data.",
                destination.display()
            )
            .into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(
        rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
        None,
        "Cancel has the focus"
    );
    visual.run_until_parked();
    assert_eq!(entries(out.path()), Vec::<PathBuf>::new());
    assert_eq!(toast_count(&mut visual), 0);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(
        wait_for_export_result(&view, &mut visual),
        format!("Exported the database to {}", destination.display())
    );
    assert_eq!(personas_in_plaintext_copy(&destination), personas);
}

#[gpui::test]
async fn cancel_after_the_copy_starts_leaves_neither_the_copy_nor_its_temporary_file(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_data_security(&view, &mut visual);
    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |_| hold.reached());
    assert!(temp_file_of(&destination).exists(), "the copy is under way");
    assert_eq!(
        operation_progress(&view, &visual).as_deref(),
        Some("Exporting…")
    );

    click(&mut visual, CANCEL_OPERATION_SELECTOR);
    hold.release();

    assert_eq!(wait_for_export_result(&view, &mut visual), CANCELLED);
    assert_eq!(entries(out.path()), Vec::<PathBuf>::new());
    assert_eq!(operation_progress(&view, &visual), None);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
}

#[gpui::test]
async fn closing_settings_leaves_the_export_running_behind_a_gear_spinner_and_ends_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);
    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |_| hold.reached());

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR).is_some());
    hold.release();

    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    assert_toast_text(
        &shown,
        &format!("Exported the database to {}", destination.display()),
    );
    assert_eq!(entries(out.path()), vec![destination.clone()]);
    assert_eq!(rendered(&mut visual, SETTINGS_SPINNER_SELECTOR), None);
}

#[gpui::test]
async fn an_export_cancelled_before_settings_closed_ends_in_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);
    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |_| hold.reached());
    click(&mut visual, CANCEL_OPERATION_SELECTOR);

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    hold.release();

    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    assert_toast_text(&shown, CANCELLED);
    assert_eq!(entries(out.path()), Vec::<PathBuf>::new());
}

#[gpui::test]
async fn an_export_that_ends_with_settings_open_offers_show_in_folder_beside_its_result(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let revealed = reveals(cx);
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);
    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |_| hold.reached());
    assert_eq!(
        rendered(&mut visual, FEEDBACK_REVEAL_SELECTOR),
        None,
        "nothing to show while the copy is made"
    );
    hold.release();
    wait_for_export_result(&view, &mut visual);

    click(&mut visual, FEEDBACK_REVEAL_SELECTOR);

    assert_eq!(*revealed.borrow(), [destination]);
    assert_eq!(toast_count(&mut visual), 0);
}

/// Starts an export that stays held, and leaves it ending after `away` moved Settings off the
/// Export row, with Settings still open.
fn export_that_ends_out_of_sight(
    cx: &mut TestAppContext,
    away: impl FnOnce(&mut VisualTestContext),
) -> (Entity<AppView>, VisualTestContext, PathBuf) {
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.keep().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);
    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |_| hold.reached());
    away(&mut visual);
    hold.release();
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    (view, visual, destination)
}

#[gpui::test]
async fn an_export_that_ends_on_another_page_is_also_a_toast_and_waits_in_its_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);

    let (view, mut visual, destination) = export_that_ends_out_of_sight(cx, |visual| {
        click(visual, section_selector(Section::General));
    });

    assert_toast_text(
        &shown,
        &format!("Exported the database to {}", destination.display()),
    );
    click(&mut visual, section_selector(Section::DataSecurity));
    assert!(export_result(&view, &visual).is_some());
}

#[gpui::test]
async fn an_export_that_ends_while_a_search_hides_its_row_is_also_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);

    let (_view, _visual, destination) = export_that_ends_out_of_sight(cx, |visual| {
        click(visual, SEARCH_SELECTOR);
        type_text(visual, "VERI");
    });

    assert_toast_text(
        &shown,
        &format!("Exported the database to {}", destination.display()),
    );
}

#[gpui::test]
async fn the_live_database_is_refused_as_the_destination_with_the_reason_in_the_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let live = adamantine_config::data_dir().join("data.db");
    let before = std::fs::read(&live).expect("the database reads");
    open_data_security(&view, &mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &live);

    let result = wait_for_export_result(&view, &mut visual);
    assert!(
        result.starts_with("Could not export the database: ")
            && result.contains("is the database being exported"),
        "{result}"
    );
    assert_eq!(std::fs::read(&live).expect("the database reads"), before);
    assert_eq!(toast_count(&mut visual), 0);
}

#[gpui::test]
async fn an_encrypted_directory_refuses_the_live_database_before_asking_to_confirm(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    let live = adamantine_config::data_dir().join("data.db");
    let before = std::fs::read(&live).expect("the database reads");
    open_data_security(&view, &mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &live);

    let result = wait_for_export_result(&view, &mut visual);
    assert!(
        result.starts_with("Could not export the database: ")
            && result.contains("is the database being exported"),
        "{result}"
    );
    assert!(
        !shown
            .borrow()
            .iter()
            .any(|text| matches!(text, FeedbackText::Question { .. })),
        "{:?}",
        shown.borrow()
    );
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(std::fs::read(&live).expect("the database reads"), before);
}

#[gpui::test]
async fn a_failure_after_settings_closed_is_a_sticky_toast_with_details(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("missing").join("copy.sqlite");
    open_data_security(&view, &mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_text(&shown, "Could not export the database");
    // Settings leaves over its exit transition, which runs on the test clock.
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &shown,
        "Could not export the database",
        &[&temp_file_of(&destination).display().to_string()],
    );
    assert_eq!(entries(out.path()), Vec::<PathBuf>::new());
}

#[gpui::test]
async fn an_export_and_its_cancellation_leave_every_row_the_height_it_had(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);
    let idle = operation_row_bounds(&mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |_| hold.reached());

    assert!(
        rendered(
            &mut visual,
            leak(settings_status_selector(Row::ExportDatabase))
        )
        .is_some()
    );
    assert_eq!(
        operation_row_bounds(&mut visual),
        idle,
        "progress here, waiting above"
    );

    click(&mut visual, CANCEL_OPERATION_SELECTOR);
    hold.release();
    assert_eq!(wait_for_export_result(&view, &mut visual), CANCELLED);

    assert_eq!(operation_row_bounds(&mut visual), idle);
}

#[gpui::test]
async fn a_failed_export_keeps_the_row_height_and_gives_the_whole_reason_under_details(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let live = adamantine_config::data_dir().join("data.db");
    open_data_security(&view, &mut visual);
    let idle = operation_row_bounds(&mut visual);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &live);
    let result = wait_for_export_result(&view, &mut visual);

    draw_next_frame(&mut visual);
    assert_eq!(operation_row_bounds(&mut visual), idle);
    click(
        &mut visual,
        leak(settings_status_details_selector(Row::ExportDatabase)),
    );
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&shown, "Export database", &[&result]);
}

#[gpui::test]
async fn cancel_and_cancelling_stand_exactly_where_export_stood(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let out = tempfile::tempdir().expect("a folder to save in");
    let destination = out.path().join("copy.sqlite");
    let hold = ExportHold::new(&destination);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_data_security(&view, &mut visual);
    let export = bounds_of(&mut visual, EXPORT_DATABASE_SELECTOR);

    click(&mut visual, EXPORT_DATABASE_SELECTOR);
    answer_save_dialog(&mut visual, &destination);
    wait_until(&mut visual, |_| hold.reached());
    assert_eq!(bounds_of(&mut visual, CANCEL_OPERATION_SELECTOR), export);

    click(&mut visual, CANCEL_OPERATION_SELECTOR);
    assert_eq!(bounds_of(&mut visual, CANCEL_OPERATION_SELECTOR), export);
    hold.release();
    wait_for_export_result(&view, &mut visual);

    assert_eq!(bounds_of(&mut visual, EXPORT_DATABASE_SELECTOR), export);
}
