//! Exporting a conversation from the "Export as" submenu of a session row or of a message: the
//! save dialog, the written file, the toasts, and the folder the next dialog opens in.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adamantine_core::session::Role;
use adamantine_gui::app_view::{
    FEEDBACK_CLOSE_SELECTOR, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REVEAL_SELECTOR, FeedbackText,
    ModelStatus,
};
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_gui::sidebar::row_selector;
use gpui::{Modifiers, Pixels, TestAppContext, VisualTestContext, point, px};
use tempfile::TempDir;
use tokio::runtime::Runtime;

use crate::support::*;

/// Down to "Export as", which follows Rename, then into its submenu, where HTML is first.
const INTO_EXPORT_AS: &str = "down down right";

/// How far right of the row menu's edge a pointer lands inside a submenu opened beside it.
const SUBMENU_REACH: Pixels = px(30.);

/// Answers the save dialog the export opens with `path`, once the export has been rendered, and
/// returns the folder the dialog opened in.
fn answer_export_dialog(visual: &mut VisualTestContext, path: Option<PathBuf>) -> PathBuf {
    wait_until(visual, |visual| visual.did_prompt_for_new_path());
    let opened_in = Rc::new(RefCell::new(PathBuf::new()));
    let seen = opened_in.clone();
    visual.simulate_new_path_selection(move |directory| {
        *seen.borrow_mut() = directory.to_path_buf();
        path
    });
    visual.run_until_parked();
    opened_in.take()
}

/// Puts the focus on the row listed at `position`, counting from 1, and opens its menu by key.
fn open_menu_by_key(visual: &mut VisualTestContext, position: usize) {
    activate_window(visual);
    keys(visual, PANE_FOCUS_KEYS[0]);
    keys(visual, &vec!["down"; position].join(" "));
    keys(visual, "shift-f10");
    assert!(menu_is_open(visual));
}

/// Exports the first session by key into `out` and waits for its toast.
fn export_to_toast(visual: &mut VisualTestContext, out: &TempDir) {
    open_menu_by_key(visual, 1);
    keys(visual, INTO_EXPORT_AS);
    keys(visual, "enter");
    answer_export_dialog(visual, Some(out.path().join("alpha.html")));
    wait_until(visual, |visual| toast_count(visual) == 1);
    // A toast takes its clicks once it has finished appearing.
    advance_feedback_clock(visual, Duration::from_secs(1));
}

/// Lets `seconds` go by one at a time, as a timer that starts the next one needs.
fn wait_seconds(visual: &VisualTestContext, seconds: u32) {
    for _ in 0..seconds {
        advance_feedback_clock(visual, Duration::from_secs(1));
    }
}

fn written(path: &Path) -> String {
    std::fs::read_to_string(path).expect("the export is written")
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .expect("the export is written")
        .permissions()
        .mode()
        & 0o777
}

#[gpui::test]
async fn the_open_sessions_menu_exports_it_as_markdown_from_the_keyboard(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Gamma", 2)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[1]));
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("gamma.md");

    open_menu_by_key(&mut visual, 1);
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "down enter");
    let opened_in = answer_export_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_eq!(opened_in, dirs::home_dir().unwrap_or_default());
    let markdown = written(&file);
    assert!(markdown.starts_with("# Conversation\n"), "{markdown}");
    assert!(
        markdown.contains("message 0") && markdown.contains("message 1"),
        "{markdown}"
    );
    #[cfg(unix)]
    assert_eq!(mode(&file), 0o600);
    assert_toast_mentions(&shown, &["Gamma", &file.display().to_string()]);
}

#[gpui::test]
async fn a_session_that_is_not_open_exports_from_its_right_click_menu(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Gamma", 2)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("alpha.jsonl");

    right_click(&mut visual, leak(row_selector(&ids[0])));
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "down down enter");
    answer_export_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    let lines: Vec<String> = written(&file).lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 2, "a header and the one message: {lines:?}");
    assert!(lines[1].contains("\"mes\":\"message 0\""), "{lines:?}");
    assert_toast_mentions(&shown, &["Alpha", &file.display().to_string()]);
    assert_eq!(
        open_id(&view, &visual).as_ref(),
        Some(&ids[1]),
        "exporting opens no session"
    );
}

#[gpui::test]
async fn only_the_open_sessions_export_falls_back_to_the_loaded_model(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Gamma", 2)]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    wait_until(&mut visual, |visual| {
        backend(&view, visual).model == ModelStatus::Ready(MOCK_MODEL.to_owned())
    });
    assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[1]));
    let out = tempfile::tempdir().expect("a directory to save in");
    let open = out.path().join("gamma.md");
    let closed = out.path().join("alpha.md");
    let model_line = format!("- **Model:** {MOCK_MODEL}\n");

    right_click(&mut visual, leak(row_selector(&ids[1])));
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "down enter");
    answer_export_dialog(&mut visual, Some(open.clone()));
    wait_until(&mut visual, |_| open.exists());
    right_click(&mut visual, leak(row_selector(&ids[0])));
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "down enter");
    answer_export_dialog(&mut visual, Some(closed.clone()));
    wait_until(&mut visual, |_| closed.exists());

    let open_markdown = written(&open);
    assert!(open_markdown.contains(&model_line), "{open_markdown}");
    let closed_markdown = written(&closed);
    assert!(
        !closed_markdown.contains("- **Model:**"),
        "a session that is not open records no model: {closed_markdown}"
    );
}

#[gpui::test]
async fn an_empty_sessions_export_entry_is_passed_over(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Empty", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    open_menu_by_key(&mut visual, 1);
    // Rename, then Delete: the disabled "Export as" between them is passed over.
    choose_from_menu(&mut visual, 2);

    assert!(dialog_open(&mut visual), "Delete asks first");
    assert!(!visual.did_prompt_for_new_path());
}

/// Right-clicks the row of session `id`, points at "Export as", the middle of the menu's three
/// entries, and clicks where the submenu's first entry, HTML, opens beside it. A click there
/// with no submenu open lands outside the menu and closes it.
fn click_html_by_pointer(visual: &mut VisualTestContext, id: &str) {
    right_click(visual, leak(row_selector(id)));
    let menu = rendered(visual, ROW_MENU_SELECTOR).expect("the menu opens");
    let export_as = menu.center();
    visual.simulate_mouse_move(export_as, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_click(
        point(menu.right() + SUBMENU_REACH, export_as.y),
        Modifiers::none(),
    );
    visual.run_until_parked();
}

#[gpui::test]
async fn an_empty_sessions_export_entry_opens_no_submenu_under_the_pointer(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Empty", 0), ("Alpha", 1)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    click_html_by_pointer(&mut visual, &ids[1]);
    // The pointer reaches HTML in a session that has messages.
    answer_export_dialog(&mut visual, None);

    click_html_by_pointer(&mut visual, &ids[0]);
    settle_stored_work(&mut visual);

    assert!(!menu_is_open(&mut visual), "nothing opened beside the menu");
    assert!(!visual.did_prompt_for_new_path());
    assert_eq!(toast_count(&mut visual), 0);
    assert!(shown.borrow().is_empty(), "{:?}", shown.borrow());
}

#[gpui::test]
async fn the_toast_of_an_export_can_be_closed_at_sight_and_hides_once_it_is_left_alone(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let out = tempfile::tempdir().expect("a directory to save in");

    export_to_toast(&mut visual, &out);
    click(&mut visual, FEEDBACK_CLOSE_SELECTOR);
    wait_seconds(&visual, 1);
    assert_eq!(toast_count(&mut visual), 0, "it was closed");

    visual.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
    export_to_toast(&mut visual, &out);
    wait_seconds(&visual, 6);
    assert_eq!(toast_count(&mut visual), 1, "it outlasts a plain toast");
    hover(&mut visual, FEEDBACK_REVEAL_SELECTOR);
    wait_seconds(&visual, 60);
    assert_eq!(toast_count(&mut visual), 1, "the pointer holds it");
    visual.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
    wait_seconds(&visual, 20);
    assert_eq!(toast_count(&mut visual), 0, "it hides once left alone");
}

#[gpui::test]
async fn the_focus_holds_the_toast_of_an_export_and_goes_to_the_composer_once_it_is_closed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let out = tempfile::tempdir().expect("a directory to save in");

    export_to_toast(&mut visual, &out);
    // The toast's close button is the last tab stop of the window.
    visual.update(|window, cx| {
        window.blur(cx);
        window.focus_prev(cx);
    });
    wait_seconds(&visual, 60);
    assert_eq!(toast_count(&mut visual), 1, "the focus holds it");
    activate_focused(&mut visual);
    wait_seconds(&visual, 1);
    assert_eq!(toast_count(&mut visual), 0, "it was closed");
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn a_failed_export_is_a_toast_whose_details_name_the_path_and_the_error(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let out = tempfile::tempdir().expect("a directory to save in");
    let unwritable = out.path().join("missing").join("alpha.html");

    open_menu_by_key(&mut visual, 1);
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "enter");
    answer_export_dialog(&mut visual, Some(unwritable.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert!(!unwritable.exists());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Toast(
            "Could not export the conversation".into()
        ))
    );
    // A toast takes its clicks once it has finished appearing.
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &shown,
        "Could not export the conversation",
        &[
            "could not write the file",
            &unwritable.display().to_string(),
        ],
    );
}

#[gpui::test]
async fn a_cancelled_dialog_writes_nothing_and_says_nothing(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    open_menu_by_key(&mut visual, 1);
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "enter");
    answer_export_dialog(&mut visual, None);
    settle_stored_work(&mut visual);

    assert_eq!(toast_count(&mut visual), 0);
    assert!(shown.borrow().is_empty(), "{:?}", shown.borrow());
}

#[gpui::test]
async fn a_save_dialog_that_fails_says_so_in_a_toast(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    open_menu_by_key(&mut visual, 1);
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "enter");
    wait_until(&mut visual, |visual| visual.did_prompt_for_new_path());
    fail_save_prompt(&mut visual);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);

    assert_toast_text(&shown, "Could not export the conversation");
}

#[gpui::test]
async fn the_next_export_opens_the_dialog_in_the_folder_of_the_last(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Gamma", 2)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let out = tempfile::tempdir().expect("a directory to save in");

    right_click(&mut visual, leak(row_selector(&ids[1])));
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "enter");
    answer_export_dialog(&mut visual, Some(out.path().join("gamma.html")));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    right_click(&mut visual, leak(row_selector(&ids[0])));
    keys(&mut visual, INTO_EXPORT_AS);
    keys(&mut visual, "enter");
    let opened_in = answer_export_dialog(&mut visual, None);

    assert_eq!(opened_in, out.path());
}

/// A reply's menu lists Retry, Copy, Edit, Fork and Raw before "Export as".
const DOWN_TO_EXPORT_AS_ON_A_REPLY: &str = "down down down down down down right";

#[gpui::test]
async fn a_messages_menu_exports_the_conversation_up_to_that_message_from_the_keyboard(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("answer.md");

    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    keys(&mut visual, DOWN_TO_EXPORT_AS_ON_A_REPLY);
    keys(&mut visual, "down enter");
    answer_export_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    let markdown = written(&file);
    assert!(
        markdown.contains("Question") && markdown.contains("Answer"),
        "{markdown}"
    );
    assert!(
        !markdown.contains("More") && !markdown.contains("Even more"),
        "the later messages are left out: {markdown}"
    );
    #[cfg(unix)]
    assert_eq!(mode(&file), 0o600);
    assert_toast_mentions(&shown, &[&file.display().to_string()]);
}

#[gpui::test]
async fn the_menu_key_opens_a_messages_export_submenu_as_well(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("question.jsonl");

    focus_message(&mut visual, 0);
    keys(&mut visual, "menu");
    // A user message lists Copy, Edit, Fork and Raw before "Export as".
    keys(&mut visual, "down down down down down right");
    keys(&mut visual, "down down enter");
    answer_export_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    let lines = written(&file).lines().count();
    assert_eq!(lines, 2, "a header and the one message");
}

#[gpui::test]
async fn a_message_still_being_stored_has_a_disabled_export_entry_that_is_passed_over(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldReplies::start(&runtime, &server, |request| {
        request.contains(r#""stream":true"#)
    });
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &held.api_url, &[]);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_until(&mut visual, |_| {
        runtime
            .block_on(server.received_requests())
            .expect("requests are recorded")
            .iter()
            .any(|request| request.url.path() == "/v1/completions")
    });
    assert_eq!(
        shown_messages(&view, &visual).len(),
        1,
        "the sent message is shown"
    );

    focus_message(&mut visual, 0);
    keys(&mut visual, "shift-f10");
    // The sent message has no stored node yet: Copy, then a disabled "Export as" that Down passes
    // over, so a second Down wraps back to Copy.
    keys(&mut visual, "down down enter");
    held.release();

    assert!(!visual.did_prompt_for_new_path());
    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("Hello")
    );
}
