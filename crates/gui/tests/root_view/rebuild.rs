//! Rebuilding the backup index from Settings.

use std::path::PathBuf;
#[cfg(unix)]
use std::time::Duration;

use adamantine_app::data_operation::DataOperation;
use adamantine_gui::app_view::{AppView, FeedbackText};
#[cfg(unix)]
use adamantine_gui::app_view::{FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_BODY_SELECTOR, CONFIRM_TEXT_SELECTOR,
};
#[cfg(unix)]
use adamantine_gui::settings_modal::CANCEL_OPERATION_SELECTOR;
use adamantine_gui::settings_modal::{REBUILD_INDEX_SELECTOR, SETTINGS_SELECTOR, Section};
use adamantine_gui::sidebar::SETTINGS_SPINNER_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};

use crate::support::*;

/// Waits for the rebuild that runs to end and returns what the Rebuild index row shows of it.
fn wait_for_rebuild_result(view: &Entity<AppView>, visual: &mut VisualTestContext) -> String {
    wait_until(visual, |visual| rebuild_result(view, visual).is_some());
    rebuild_result(view, visual).expect("the result is shown")
}

/// The copies of the old index that rebuilds left in the backups folder.
fn old_index_copies() -> Vec<PathBuf> {
    std::fs::read_dir(adamantine_config::data_dir().join("backups"))
        .expect("the backups folder lists")
        .map(|entry| entry.expect("an entry reads").path())
        .filter(|path| {
            let name = path.file_name().expect("a file").to_string_lossy();
            name.starts_with("index.json.") && name.ends_with(".bak")
        })
        .collect()
}

fn only_index_copy() -> PathBuf {
    let copies = old_index_copies();
    let [copy] = copies.as_slice() else {
        panic!("one copy was taken: {copies:?}");
    };
    copy.clone()
}

fn copied_aside_line() -> String {
    format!(
        "The old index was copied to {}.",
        only_index_copy().display()
    )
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
        std::fs::read(only_index_copy()).expect("the copy reads"),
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
        old_index_copies().is_empty(),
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
        std::fs::read(only_index_copy()).expect("the copy reads"),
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
        old_index_copies().is_empty(),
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
async fn a_rebuild_that_can_use_no_file_asks_with_the_reasons_and_then_starts_an_empty_index(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    take_points(1);
    let file = point_file(0);
    std::fs::write(&file, "damaged").expect("the only backup file is damaged");
    std::fs::write(backup_index_path(), "not an index").expect("the index is damaged");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    let name = file.file_name().expect("a file").to_string_lossy();
    let body = match shown.borrow().last() {
        Some(FeedbackText::Question { body, .. }) => body.clone(),
        other => panic!("a question is asked: {other:?}"),
    };
    assert!(
        body.starts_with(
            "The rebuild found no backup file it can use. Replacing the index starts an empty \
             one, so that new backup points can be taken. The old index, which cannot be read, \
             stays copied aside.\n\nThese files stay in the backups folder:\nskipping "
        ) && body.contains(&*name),
        "{body}"
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let result = wait_for_rebuild_result(&view, &mut visual);
    assert!(
        result.starts_with("Rebuilt the index with 0 backup points. 1 file could not be used."),
        "{result}"
    );
    take_points(1);
    assert_eq!(indexed_points_newest_first().len(), 1);
}

#[gpui::test]
async fn a_rebuild_without_the_salt_is_refused_and_offers_no_empty_index(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let header = adamantine_backup::format::seal_base(b"lost", &[0; 32]).expect("it seals");
    let backups = adamantine_config::data_dir().join("backups");
    std::fs::create_dir_all(&backups).expect("the backups folder is created");
    std::fs::write(backups.join("20200101T000000.000Z-base.bak"), header.file)
        .expect("an encrypted backup is there");
    std::fs::write(backup_index_path(), "not an index").expect("the index is damaged");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);

    click(&mut visual, REBUILD_INDEX_SELECTOR);

    let result = wait_for_rebuild_result(&view, &mut visual);
    assert!(
        result.contains(".salt is missing, and no encrypted backup opens without it"),
        "{result}"
    );
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(backup_index_bytes(), b"not an index");
    drop(data_dir);
}

#[gpui::test]
async fn a_question_too_long_for_the_window_keeps_its_buttons_and_scrolls_by_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let backups = adamantine_config::data_dir().join("backups");
    std::fs::create_dir_all(&backups).expect("the backups folder is created");
    for minute in 10..50 {
        let name = format!("20200101T00{minute}00.000Z-base.bak");
        std::fs::write(backups.join(name), "damaged").expect("a damaged backup is written");
    }
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let window = size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT));
    visual.simulate_resize(window);
    open_settings_at(&mut visual, Section::DataSecurity);

    click_in_settings(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    let accept = bounds_of(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert!(
        accept.bottom() <= window.height && accept.right() <= window.width,
        "{accept:?} outside {window:?}"
    );
    let body = bounds_of(&mut visual, CONFIRM_BODY_SELECTOR);
    assert!(
        body.bottom() <= accept.top() && body.size.height > px(0.),
        "{body:?} over {accept:?}"
    );

    let mut text_top = |keys: &str| {
        visual.simulate_keystrokes(keys);
        bounds_of(&mut visual, CONFIRM_TEXT_SELECTOR).top()
    };
    let top = text_top("up");
    let line_down = text_top("down");
    let page_down = text_top("pagedown");
    assert!(
        page_down < line_down && line_down < top,
        "{top} {line_down} {page_down}"
    );
    assert_eq!(text_top("pageup up up"), top);

    visual.simulate_resize(size(px(1200.), px(800.)));
    let in_a_larger_window = bounds_of(&mut visual, CONFIRM_BODY_SELECTOR);
    assert!(
        in_a_larger_window.size.height > body.size.height,
        "{in_a_larger_window:?}"
    );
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
