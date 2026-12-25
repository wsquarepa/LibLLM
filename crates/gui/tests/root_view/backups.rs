//! Backup points in Settings, Back up now, the hourly and closing backups, the backup settings
//! and an unavailable backup index.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::backup_points::back_up_now;
use adamantine_app::data_operation::DataOperation;
use adamantine_app::settings::NumberSetting;
use adamantine_backup::index::BackupType;
use adamantine_core::config::BackupConfig;
use adamantine_gui::app_view::{
    AppView, BACKUP_INDEX_SETTINGS_SELECTOR, CLOSE_WITHOUT_BACKUP_SELECTOR,
    FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR, FeedbackText,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::import_view::IMPORT_COMMIT_SELECTOR;
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR;
use adamantine_gui::settings_modal::{
    BACK_UP_NOW_SELECTOR, BACKUP_INDEX_NOTICE_SELECTOR, BACKUP_POINTS_NOTICE_SELECTOR,
    BACKUPS_ENABLED_SELECTOR, BREADCRUMB_SELECTOR, EXPORT_DATABASE_SELECTOR, Field,
    INDEX_UNAVAILABLE_NOTE, NOTICE_SELECTOR, REBUILD_INDEX_SELECTOR, REPLACE_DATABASE_SELECTOR,
    Row, SEARCH_SELECTOR, Section, VERIFY_SELECTOR, backup_point_date_selector,
    backup_point_selector, backup_point_status_selector, number_selector, restore_selector,
    section_selector, settings_row_selector, settings_status_selector,
};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{Bounds, Entity, Pixels, Size, TestAppContext, VisualTestContext, point, px, size};
use gpui_component::WindowExt as _;
use tokio::runtime::Runtime;

use crate::support::*;

#[gpui::test]
async fn data_and_security_lists_a_plaintext_directorys_points_newest_first_as_not_encrypted(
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
        .map(|id| (id, "Not encrypted".to_owned()))
        .collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(listed_points(&view, &visual), expected);
    assert!(rendered(&mut visual, "settings-heading-Backups").is_some());
    assert!(rendered(&mut visual, leak(backup_point_selector(&expected[0].0))).is_some());
}

#[gpui::test]
async fn the_point_list_has_a_heading_a_labelled_restore_and_buttons_of_one_width(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = data_and_security_with_one_point(cx);

    let heading = bounds_of(&mut visual, "settings-heading-Backup points");
    let [point] = &indexed_points_newest_first()[..] else {
        panic!("one point is taken");
    };
    let row = bounds_of(&mut visual, leak(backup_point_selector(point)));
    assert!(heading.bottom() <= row.top(), "{heading:?} {row:?}");
    let restore = bounds_of(&mut visual, leak(restore_selector(point)));
    assert!(
        restore.size.width > restore.size.height * 2.,
        "{restore:?} has room for its word"
    );
    let buttons = [
        BACK_UP_NOW_SELECTOR,
        VERIFY_SELECTOR,
        REBUILD_INDEX_SELECTOR,
        REPLACE_DATABASE_SELECTOR,
        EXPORT_DATABASE_SELECTOR,
    ]
    .map(|button| bounds_of(&mut visual, button).size.width);
    assert_eq!(buttons, [buttons[0]; 5]);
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
        [(on_disk[0].clone(), "Not encrypted".to_owned())]
    );
    assert_eq!(
        backup_note(&view, &visual).as_deref(),
        Some("A backup point was taken.")
    );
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
    assert!(note.starts_with("Could not back up: "), "{note}");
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
    assert_eq!(
        backup_note(&view, &visual).as_deref(),
        Some("A backup point was taken.")
    );
    assert_eq!(indexed_points_newest_first().len(), 1);
}

fn wait_for_listed_points(view: &Entity<AppView>, visual: &mut VisualTestContext, count: usize) {
    wait_until(visual, |visual| {
        listed_point_count(view, visual) == Some(count)
            && view
                .read_with(visual, |view, _| view.data_operations().running())
                .is_none()
    });
}

/// Where the rows that report an operation and the top of the point list start. The list grows
/// with its points, so only where it starts says that nothing above it moved.
fn reporting_rows(visual: &mut VisualTestContext) -> Vec<gpui::Point<gpui::Pixels>> {
    let mut rows = operation_row_bounds(visual).to_vec();
    rows.push(bounds_of(
        visual,
        leak(settings_row_selector(Row::BackupPoints)),
    ));
    rows.into_iter().map(|bounds| bounds.origin).collect()
}

/// Takes a point, then fails to, and checks that what the row says of each moves no row.
fn back_up_now_succeeds_then_fails_and_moves_no_row(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) {
    wait_for_listed_points(view, visual, 1);
    scroll_settings_to(visual, BACK_UP_NOW_SELECTOR);
    let idle = reporting_rows(visual);

    click(visual, BACK_UP_NOW_SELECTOR);
    assert_eq!(
        backup_note(view, visual).as_deref(),
        Some("A backup point was taken.")
    );
    wait_for_listed_points(view, visual, 2);
    assert_eq!(reporting_rows(visual), idle);
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is damaged");
    start_back_up_now(view, visual);
    visual.run_until_parked();
    let failure = backup_note(view, visual).expect("the failure is shown");
    assert!(failure.starts_with("Could not back up: "), "{failure}");
    assert_eq!(reporting_rows(visual), idle);
    std::fs::remove_file(adamantine_config::config_path()).expect("config is repaired");
}

#[gpui::test]
async fn what_back_up_now_says_in_its_row_moves_no_row_at_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(1);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(480.), px(360.)));
    open_settings_at(&mut visual, Section::DataSecurity);

    back_up_now_succeeds_then_fails_and_moves_no_row(&view, &mut visual);
}

/// Takes a point, fails to, and restores, in a window of `window`, and checks that what is said of
/// each moves no row: the restore's result stands beside the backup points' heading.
fn what_back_up_now_and_a_restore_say_moves_no_row(cx: &mut TestAppContext, window: Size<Pixels>) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(window);
    open_settings_at(&mut visual, Section::DataSecurity);
    back_up_now_succeeds_then_fails_and_moves_no_row(&view, &mut visual);
    show_listed_points(&view, &mut visual, 2);
    let before = reporting_rows(&mut visual);
    let heading = bounds_of(&mut visual, "settings-heading-Backup points");
    let breadcrumb = bounds_of(&mut visual, BREADCRUMB_SELECTOR);

    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(
        restore_result(&view, &visual).as_deref(),
        Some("The backup point is restored. The replaced data is kept as a safety copy.")
    );
    wait_for_listed_points(&view, &mut visual, 2);
    draw_next_frame(&mut visual);
    let said = bounds_of(
        &mut visual,
        leak(settings_status_selector(Row::BackupPoints)),
    );
    assert!(
        said.left() >= heading.right() && said.right() <= window.width,
        "beside the heading: {said:?} {heading:?}"
    );
    assert_eq!(rendered(&mut visual, NOTICE_SELECTOR), None);
    assert_eq!(reporting_rows(&mut visual), before);
    assert_eq!(
        bounds_of(&mut visual, "settings-heading-Backup points"),
        heading
    );
    assert_eq!(bounds_of(&mut visual, BREADCRUMB_SELECTOR), breadcrumb);
}

#[gpui::test]
async fn what_back_up_now_and_a_restore_say_moves_no_row_at_a_normal_window(
    cx: &mut TestAppContext,
) {
    what_back_up_now_and_a_restore_say_moves_no_row(cx, size(px(1200.), px(800.)));
}

#[gpui::test]
async fn what_back_up_now_and_a_restore_say_moves_no_row_at_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let window = size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT));
    what_back_up_now_and_a_restore_say_moves_no_row(cx, window);
}

#[gpui::test]
async fn a_restore_result_stays_when_the_backup_index_then_cannot_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_a_backup_index_that_opens(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    let (point, _) = listed_points(&view, &visual).remove(0);
    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);
    let said = leak(settings_status_selector(Row::BackupPoints));
    scroll_settings_to(&mut visual, "settings-heading-Backup points");
    assert!(rendered(&mut visual, said).is_some());

    strand_a_passkey_change();
    scroll_settings_to(&mut visual, BACK_UP_NOW_SELECTOR);
    click(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, BACKUP_INDEX_NOTICE_SELECTOR).is_some()
    });

    assert!(rendered(&mut visual, said).is_some());
    assert_eq!(rendered(&mut visual, BACKUP_POINTS_NOTICE_SELECTOR), None);
    let why_none = leak(settings_status_selector(Row::BackUpNow));
    assert!(
        rendered(&mut visual, why_none).is_some(),
        "the row the index now locks keeps why no backup was taken"
    );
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
    settle_stored_work(visual);
}

fn change_the_database(view: &Entity<AppView>, visual: &VisualTestContext) {
    view.read_with(visual, |view, _| {
        view.database()
            .expect("the database is open")
            .insert_persona(&adamantine_core::persona::PersonaFile {
                name: "Alice".to_owned(),
                persona: "curious".to_owned(),
            })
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

    let redraws = Rc::new(Cell::new(0));
    let counted = redraws.clone();
    let _watching =
        visual.update(|_, cx| cx.observe(&view, move |_, _| counted.set(counted.get() + 1)));
    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);
    assert_eq!(
        indexed_points_newest_first().len(),
        1,
        "an unchanged database gets no new point"
    );
    assert!(
        redraws.get() > 0,
        "what waited for the backup is drawn again"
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
    // A toast takes its clicks once it has finished appearing.
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&feedback, "The hourly backup failed", &["backups"]);
}

/// The closing backup is over, and the close waits for a write asked for since.
#[gpui::test]
async fn no_hourly_backup_begins_while_the_window_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    turn_backups_off_in_the_config_file();
    advance_clock(&mut visual, Duration::from_secs(59 * 60));
    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_for_the_closing_backup_to_begin(&view, &mut visual);
    let held = view.update(&mut visual, |view, cx| view.hold_writes(cx));
    wait_for_the_closing_backup_to_end(&view, &mut visual);

    visual.executor().advance_clock(Duration::from_secs(2 * 60));
    visual.run_until_parked();

    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        None
    );
    drop(held);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn a_window_that_stays_open_gets_its_hourly_backup_at_the_next_tick(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let backups = adamantine_config::data_dir().join("backups");
    // A file where the backups directory belongs makes the closing backup fail.
    std::fs::write(&backups, "").expect("file is written");
    advance_clock(&mut visual, Duration::from_secs(59 * 60));
    assert!(!visual.simulate_close());
    wait_until(&mut visual, |visual| {
        rendered(visual, CLOSE_WITHOUT_BACKUP_SELECTOR).is_some()
    });
    std::fs::remove_file(&backups).expect("file is removed");
    press(&mut visual, "escape");

    advance_clock(&mut visual, Duration::from_secs(2 * 60));

    assert_eq!(indexed_points_newest_first().len(), 1);
}

/// Opens the app on a plaintext directory whose only full backup is damaged, with a change to back
/// up.
fn open_with_a_damaged_full_backup(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext) {
    let startup = plaintext_startup();
    take_points(1);
    damage_the_newest_point();
    let (view, visual) = open_visual_app_with(cx, startup);
    change_the_database(&view, &visual);
    (view, visual)
}

#[gpui::test]
async fn an_hourly_backup_after_a_damaged_full_one_is_taken_and_warns_once(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_damaged_full_backup(cx);

    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);

    assert_eq!(indexed_points_newest_first().len(), 2);
    assert_toast_text(
        &feedback,
        "A new full backup was taken, because the last one cannot be read. Check backups shows \
         which points are lost.",
    );
    view.read_with(&visual, |view, _| {
        view.database()
            .expect("the database is open")
            .insert_system_prompt(uuid::Uuid::new_v4(), "another change", "text")
            .expect("a system prompt is stored");
    });
    advance_clock(&mut visual, AN_HOUR_AND_A_TICK);
    assert_eq!(indexed_points_newest_first().len(), 3);
    assert_eq!(
        toast_count(&mut visual),
        1,
        "the next backup has a new base"
    );
}

#[gpui::test]
async fn back_up_now_after_a_damaged_full_backup_says_so_in_its_row_and_moves_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_damaged_full_backup(cx);
    for window in [
        size(px(1200.), px(800.)),
        size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)),
    ] {
        visual.simulate_resize(window);
        open_settings_at(&mut visual, Section::DataSecurity);
        scroll_settings_to(&mut visual, BACK_UP_NOW_SELECTOR);
        let idle = reporting_rows(&mut visual);

        click(&mut visual, BACK_UP_NOW_SELECTOR);

        assert_eq!(
            backup_note(&view, &visual).as_deref(),
            Some(
                "A full backup point was taken, because the last full backup cannot be read. \
                 Check backups shows which points are lost."
            )
        );
        assert_eq!(reporting_rows(&mut visual), idle);
        damage_the_newest_point();
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
    }
}

#[gpui::test]
async fn replacing_the_database_after_a_damaged_full_backup_says_so_and_moves_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_damaged_full_backup(cx);
    let id = adamantine_core::session::generate_session_id();
    let (_copy_dir, copy) = plaintext_copy_with_session(&id, "From the file");
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    open_settings_at(&mut visual, Section::DataSecurity);
    scroll_settings_to(&mut visual, REPLACE_DATABASE_SELECTOR);
    let idle = reporting_rows(&mut visual);

    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(
        replace_result(&view, &visual).as_deref(),
        Some(
            "The database is replaced. A new full backup was taken, because the last one cannot \
             be read. Check backups shows which points are lost."
        )
    );
    assert_eq!(reporting_rows(&mut visual), idle);
}

#[gpui::test]
async fn an_import_replace_after_a_damaged_full_backup_says_so_in_its_status_and_toast(
    cx: &mut TestAppContext,
) {
    const SAID: &str = "Imported 1 of 1. A new full backup was taken, because the last one cannot \
                        be read. Check backups shows which points are lost.";
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_damaged_full_backup(cx);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    commit_import(&view, &mut visual);
    let ask_to_replace = |visual: &mut VisualTestContext| {
        drop_files(visual, position, &paths);
        import_rows(&view, visual);
        choose_replace(visual, 0, 0);
        click(visual, CONFIRM_ACCEPT_SELECTOR);
    };

    ask_to_replace(&mut visual);
    commit_import(&view, &mut visual);
    assert_eq!(import_status(&view, &visual).as_deref(), Some(SAID));

    damage_the_newest_point();
    ask_to_replace(&mut visual);
    // The backup waits for this lock, so the commit is still running when the Library closes.
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    assert_toast_text(&feedback, SAID);
}

#[gpui::test]
async fn closing_after_a_damaged_full_backup_takes_a_new_one_and_asks_nothing(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_a_damaged_full_backup(cx);

    assert!(!visual.simulate_close(), "the backup is taken first");
    wait_until(&mut visual, |_| {
        cx.update(|cx| cx.windows().is_empty()) || !feedback.borrow().is_empty()
    });

    assert_eq!(*feedback.borrow(), []);
    assert_eq!(indexed_points_newest_first().len(), 2);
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

fn backup_index_notice(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual)
        .read_with(visual, |settings, _| settings.backup_index_notice())
        .map(|notice| notice.to_string())
}

fn backup_actions_locked(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<Option<String>> {
    settings_modal(view, visual).read_with(visual, |settings, cx| {
        BACKUP_ACTION_ROWS
            .map(|row| settings.locked_reason(row, cx))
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
    let steps = backup_index_notice(&view, &visual).expect("the steps are shown");
    let delete = format!("1. Delete '{}'", rekey_journal_path().display());
    assert!(steps.contains(&delete), "{steps}");
    let heading = bounds_of(&mut visual, "settings-heading-Backups");
    let notice = bounds_of(&mut visual, BACKUP_INDEX_NOTICE_SELECTOR);
    assert!(heading.right() <= notice.left(), "{heading:?} {notice:?}");
    assert!(
        heading.contains(&point(heading.left(), notice.center().y)),
        "one line, level with the heading: {heading:?} {notice:?}"
    );
    let status = bounds_of(&mut visual, leak(settings_status_selector(Row::Passkey)));
    let passkey = bounds_of(&mut visual, leak(settings_row_selector(Row::Passkey)));
    assert!(passkey.contains(&status.center()), "{passkey:?} {status:?}");
    assert_eq!(
        rendered(
            &mut visual,
            leak(format!("settings-note-{INDEX_UNAVAILABLE_NOTE}"))
        ),
        None,
        "no row adds a line for it"
    );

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

    std::fs::remove_file(rekey_journal_path()).expect("the step is done");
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

    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_none()));
    open_settings_at(&mut visual, Section::DataSecurity);
    let passkey_locked = settings_modal(&view, &visual).read_with(&visual, |settings, cx| {
        settings.locked_reason(Row::Passkey, cx)
    });
    assert_eq!(passkey_locked.as_deref(), Some(INDEX_UNAVAILABLE_NOTE));
    let steps = backup_index_notice(&view, &visual).expect("the steps are shown");
    assert!(
        steps.ends_with("Then close and reopen Settings."),
        "{steps}"
    );
    assert_eq!(toast_count(&mut visual), 1);

    std::fs::remove_file(rekey_journal_path()).expect("the step is done");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_points(&view, visual).len() == 1
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_eq!(toast_count(&mut visual), 0, "the toast is withdrawn");
    let passkey_locked = settings_modal(&view, &visual).read_with(&visual, |settings, cx| {
        settings.locked_reason(Row::Passkey, cx)
    });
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
    let steps = backup_index_notice(&view, &visual).expect("the steps are shown");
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
        backup_points_status(&view, visual).is_some_and(|status| {
            status.starts_with(
                "The list of backup points is damaged. Use Rebuild index to repair it.\n",
            )
        })
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_eq!(toast_count(&mut visual), 0, "the toast is withdrawn");
}

#[gpui::test]
async fn a_damaged_list_keeps_the_programs_reason_under_details_at_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    std::fs::create_dir_all(adamantine_config::data_dir().join("backups"))
        .expect("the backups folder is made");
    std::fs::write(backup_index_path(), "not an index").expect("the index is damaged");
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        backup_points_status(&view, visual).is_some()
            && rendered(visual, "settings-backup-points-status-details").is_some()
    });

    click_in_settings(&mut visual, "settings-backup-points-status-details");

    assert_report_text(
        &shown,
        "Backup points",
        &["Use Rebuild index", "failed to parse index file"],
    );
}

#[gpui::test]
async fn a_list_that_fails_to_read_for_another_reason_keeps_the_reason(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    std::fs::create_dir_all(backup_index_path()).expect("a folder stands where the index belongs");

    open_settings_at(&mut visual, Section::DataSecurity);

    wait_until(&mut visual, |visual| {
        backup_points_status(&view, visual)
            .is_some_and(|status| status.starts_with("The backup points could not be read: "))
    });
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

    let error = replace_result(&view, &visual).expect("the failure is shown");
    let said = leak(settings_status_selector(Row::ReplaceDatabase));
    assert!(
        rendered(&mut visual, said).is_some(),
        "the row says it though it is disabled"
    );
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
    advance_feedback_clock(&visual, Duration::from_secs(1));
    wait_until(&mut visual, |visual| toast_count(visual) == 0);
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

#[gpui::test]
async fn the_backup_switch_and_a_retention_number_are_saved_to_config(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    type_text(&mut visual, "keep all");
    assert!(row_shown(
        &mut visual,
        Row::Number(NumberSetting::KeepAllDays)
    ));

    type_into(
        &mut visual,
        number_selector(NumberSetting::KeepAllDays),
        "3",
    );
    assert_eq!(saved_config().backup.keep_all_days, 3);

    type_into(
        &mut visual,
        number_selector(NumberSetting::KeepAllDays),
        "three",
    );
    let error = refusal(&view, &visual, Row::Number(NumberSetting::KeepAllDays))
        .expect("the refusal is shown");
    assert_eq!(
        error,
        "Keep all (days) must be a whole number of 0 or more, not \"three\""
    );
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
    type_text(&mut visual, "between full backups");
    keys(&mut visual, "tab tab tab");
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "4");
    keys(&mut visual, "enter");
    assert_eq!(saved_config().backup.rebase_hard_ceiling, 4);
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
    new_blank_chat(&view, &mut visual);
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
async fn a_backup_that_fails_on_closing_is_reported_with_a_way_to_close_without_one(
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
    new_blank_chat(&view, &mut visual);
    send_message(&view, &mut visual, "Keep this safe");
    // A file where the backups directory belongs makes the snapshot fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("file is written");

    type_message(&mut visual, "Not sent");

    assert!(!visual.simulate_close());
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    assert_eq!(toast_count(&mut visual), 0);
    assert_report_text(
        &feedback,
        "The backup taken on closing failed",
        &["backups"],
    );
    press(&mut visual, "escape");
    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "the window stays");

    assert!(!visual.simulate_close());
    assert!(
        last_question(&feedback).contains("is not sent"),
        "a window that stayed gives nothing up"
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CLOSE_WITHOUT_BACKUP_SELECTOR).is_some()
    });
    click(&mut visual, CLOSE_WITHOUT_BACKUP_SELECTOR);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn a_window_kept_open_after_its_closing_backup_failed_stays_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let backups = adamantine_config::data_dir().join("backups");
    // A file where the backups directory belongs makes the snapshot fail.
    std::fs::write(&backups, "").expect("file is written");
    assert!(!visual.simulate_close());
    wait_until(&mut visual, |visual| {
        rendered(visual, CLOSE_WITHOUT_BACKUP_SELECTOR).is_some()
    });
    std::fs::remove_file(&backups).expect("file is removed");

    assert!(!visual.simulate_close(), "the window waits for the answer");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    wait_for_the_closing_backup_to_end(&view, &mut visual);
    visual.run_until_parked();

    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert!(!visual.simulate_close());
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

/// Opens Data & security of a plaintext directory and takes a first backup point there.
fn data_and_security_with_one_point(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    click_in_settings(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_for_restore(&view, &mut visual);
    (view, visual)
}

#[gpui::test]
async fn back_up_now_uses_the_retention_number_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    type_a_rebase_ceiling_of_zero_without_leaving(&mut visual);

    click_in_settings(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(saved_config().backup.rebase_hard_ceiling, 0);
    assert_eq!(
        indexed_point_types_newest_first(),
        [BackupType::Base, BackupType::Base]
    );
}

#[gpui::test]
async fn a_backup_point_lines_up_with_the_rows_above_and_tells_how_it_is_stored_on_hover(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    show_listed_points(&view, &mut visual, 1);
    let point = settings_modal(&view, &visual).read_with(&visual, |settings, _| {
        let points = settings.backup_points().expect("the points are read");
        points.as_ref().expect("they can be read")[0].clone()
    });

    let title = bounds_of(&mut visual, "settings-title-Back up now");
    let button = bounds_of(&mut visual, BACK_UP_NOW_SELECTOR);
    let date = bounds_of(&mut visual, leak(backup_point_date_selector(&point.id)));
    let restore = bounds_of(&mut visual, leak(restore_selector(&point.id)));
    assert_eq!(date.left(), title.left());
    assert_eq!(restore.right(), button.right());
    assert_eq!(
        rendered(&mut visual, leak(backup_point_status_selector(&point.id))),
        None,
        "not encrypted is how every point of this directory is"
    );

    let stored = leak(point.storage_label());
    assert_eq!(rendered(&mut visual, stored), None);
    hover(&mut visual, leak(backup_point_date_selector(&point.id)));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, stored).is_some(), "{stored}");
}

#[gpui::test]
async fn back_up_now_runs_past_a_refused_text_it_does_not_read(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    click(&mut visual, section_selector(Section::Connection));
    type_into(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
    click(&mut visual, section_selector(Section::DataSecurity));

    click_in_settings(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(indexed_point_types_newest_first().len(), 2);
    assert_eq!(settings_error(&view, &visual), None);
}

#[gpui::test]
async fn back_up_now_says_in_its_row_which_retention_number_keeps_it_from_running(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    let keep_all = number_selector(NumberSetting::KeepAllDays);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    draw_next_frame(&mut visual);
    scroll_settings_to(&mut visual, keep_all);
    type_into(&mut visual, keep_all, "three");
    let row = bounds_of(&mut visual, leak(settings_row_selector(Row::BackUpNow)));

    click_in_settings(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_for_restore(&view, &mut visual);

    let reason = backup_note(&view, &visual).expect("the row says why");
    assert!(
        reason.starts_with("Not started: Keep all (days) must be "),
        "{reason}"
    );
    assert_eq!(settings_error(&view, &visual), None);
    assert_eq!(indexed_point_types_newest_first(), [BackupType::Base]);
    assert!(
        rendered(&mut visual, leak(settings_status_selector(Row::BackUpNow))).is_some(),
        "{reason}"
    );
    let after = bounds_of(&mut visual, leak(settings_row_selector(Row::BackUpNow)));
    assert_eq!(after.size, row.size, "the line was reserved");

    type_into(&mut visual, keep_all, "3");
    assert_eq!(backup_note(&view, &visual), None, "the reason is gone");
}

#[gpui::test]
async fn replacing_the_database_backs_up_with_the_retention_number_still_being_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    let id = adamantine_core::session::generate_session_id();
    let (_copy_dir, copy) = plaintext_copy_with_session(&id, "From the file");
    type_a_rebase_ceiling_of_zero_without_leaving(&mut visual);

    click_in_settings(&mut visual, REPLACE_DATABASE_SELECTOR);
    visual.simulate_path_prompt_response(|_| Some(vec![copy.clone()]));
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert_eq!(saved_config().backup.rebase_hard_ceiling, 0);
    assert_eq!(
        indexed_point_types_newest_first(),
        [BackupType::Base, BackupType::Base]
    );
}

#[gpui::test]
async fn verify_keeps_a_retention_number_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    type_a_rebase_ceiling_of_zero_without_leaving(&mut visual);

    click_in_settings(&mut visual, VERIFY_SELECTOR);
    wait_for_verify_result(&view, &mut visual);
    wait_for_restore(&view, &mut visual);
    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert_eq!(saved_config().backup.rebase_hard_ceiling, 0);
}

#[gpui::test]
async fn rebuild_index_keeps_a_retention_number_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = data_and_security_with_one_point(cx);
    type_a_rebase_ceiling_of_zero_without_leaving(&mut visual);

    click_in_settings(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rebuild_result(&view, visual).is_some()
    });
    wait_for_restore(&view, &mut visual);
    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert_eq!(saved_config().backup.rebase_hard_ceiling, 0);
}

#[gpui::test]
async fn the_backup_switch_keeps_a_retention_number_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = data_and_security_with_one_point(cx);
    type_a_rebase_ceiling_of_zero_without_leaving(&mut visual);

    click_in_settings(&mut visual, BACKUPS_ENABLED_SELECTOR);

    assert!(!saved_config().backup.enabled);
    assert_eq!(saved_config().backup.rebase_hard_ceiling, 0);
}

/// Where each heading and row of Data & security stands.
fn data_and_security_places(
    visual: &mut VisualTestContext,
) -> Vec<(String, Option<Bounds<Pixels>>)> {
    let rows = [
        Row::Passkey,
        Row::BackupsEnabled,
        Row::BackUpNow,
        Row::Verify,
        Row::RebuildIndex,
        Row::ReplaceDatabase,
        Row::ExportDatabase,
        Row::Number(NumberSetting::KeepAllDays),
        Row::Number(NumberSetting::KeepDailyDays),
        Row::Number(NumberSetting::KeepWeeklyDays),
        Row::Number(NumberSetting::RebaseThresholdPercent),
        Row::Number(NumberSetting::RebaseHardCeiling),
        Row::BackupPoints,
    ];
    ["Backups", "Retention", "Backup points"]
        .into_iter()
        .map(|heading| format!("settings-heading-{heading}"))
        .chain(rows.map(settings_row_selector))
        .map(|selector| {
            let place = rendered(visual, leak(selector.clone()));
            (selector, place)
        })
        .collect()
}

/// Presses Back up now over a journal stranded since Settings opened, which finds the index
/// unable to open, and checks that nothing on the page moved.
fn back_up_now_on_a_stranded_journal_moves_nothing(cx: &mut TestAppContext, window: Size<Pixels>) {
    let (view, mut visual) = unlock_with_a_backup_index_that_opens(cx);
    open_settings_at(&mut visual, Section::DataSecurity);
    wait_until(&mut visual, |visual| {
        listed_point_count(&view, visual).is_some_and(|count| count > 0)
    });
    visual.simulate_resize(window);
    visual.run_until_parked();
    let point = listed_points(&view, &visual)[0].0.clone();
    strand_a_passkey_change();
    scroll_settings_to(&mut visual, BACK_UP_NOW_SELECTOR);
    let before = data_and_security_places(&mut visual);

    click(&mut visual, BACK_UP_NOW_SELECTOR);
    wait_until(&mut visual, |visual| {
        backup_index_notice(&view, visual).is_some()
            && view.read_with(visual, |view, _| view.data_operations().running().is_none())
    });

    assert_eq!(data_and_security_places(&mut visual), before);
    assert!(rendered(&mut visual, BACKUP_INDEX_NOTICE_SELECTOR).is_some());
    assert!(rendered(&mut visual, leak(settings_status_selector(Row::Passkey))).is_some());

    // The point stays listed, with its actions not on offer and the reason at its heading. The
    // toast would cover it.
    assert!(rendered(&mut visual, BACKUP_POINTS_NOTICE_SELECTOR).is_some());
    visual.update(|window, cx| window.clear_notifications(cx));
    visual.run_until_parked();
    let row = leak(backup_point_selector(&point));
    scroll_settings_to(&mut visual, row);
    right_click(&mut visual, row);
    assert!(!menu_is_open(&mut visual));
}

#[gpui::test]
async fn an_index_found_unable_to_open_moves_no_row_in_a_large_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    back_up_now_on_a_stranded_journal_moves_nothing(cx, size(px(1200.), px(800.)));
}

#[gpui::test]
async fn an_index_found_unable_to_open_moves_no_row_in_a_small_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    back_up_now_on_a_stranded_journal_moves_nothing(cx, size(px(520.), px(400.)));
}

#[gpui::test]
async fn a_search_for_restore_finds_the_point_list_while_the_index_cannot_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = unlock_with_an_unresolvable_passkey_change(cx);
    visual.update(|window, cx| window.clear_notifications(cx));
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::General);

    click(&mut visual, SEARCH_SELECTOR);
    type_text(&mut visual, "restore");

    assert!(row_shown(&mut visual, Row::BackupPoints));
    let status = settings_modal(&view, &visual)
        .read_with(&visual, |settings, _| settings.backup_points_status());
    assert_eq!(status.as_deref(), Some(INDEX_UNAVAILABLE_NOTE));
}
