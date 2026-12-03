//! Code blocks in a message: the header's Copy, the message menu's Copy code, and the Copied
//! feedback after a copy.

use std::time::Duration;

use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{CodeCopy, body_selector, copy_selector};
use adamantine_gui::copy_feedback::COPIED_SELECTOR;
use gpui::{Bounds, Entity, Pixels, TestAppContext, VisualTestContext};
use tempfile::TempDir;

use crate::support::*;

/// A block at the top level, one in a list item and a bare one in a block quote, whose
/// container indentation is not part of their code.
const THREE_BLOCKS: &str = "Top:\n\n```python\nprint(\"top\")\n```\n\n- In a list:\n\n  ```rust\n  fn listed() {}\n  ```\n\n> Quoted:\n>\n> ```\n> quoted line\n>   indented\n> ```";
const ONE_BLOCK: &str = "Run:\n\n```sh\nls -la\n```";
/// How long the check stays on a Copy button.
const FEEDBACK: Duration = Duration::from_secs(2);

/// Opens a chat whose reply is `reply`, in a data directory that lasts as long as the
/// returned guard.
fn open_reply(
    cx: &mut TestAppContext,
    reply: &str,
) -> (TempDir, Entity<AppView>, VisualTestContext) {
    let data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Show me"), (Role::Assistant, reply)],
    );
    (data_dir, view, visual)
}

fn clipboard_text(visual: &mut VisualTestContext) -> Option<String> {
    visual.read_from_clipboard().and_then(|item| item.text())
}

/// Where "Copied" is announced, beside the Copy button that shows a check.
fn copied_bounds(visual: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    rendered(visual, COPIED_SELECTOR)
}

fn wait_out_feedback(visual: &mut VisualTestContext) {
    visual.executor().advance_clock(FEEDBACK);
    visual.run_until_parked();
}

#[gpui::test]
async fn each_blocks_copy_is_a_tab_stop_that_copies_exactly_its_code(cx: &mut TestAppContext) {
    let (_data_dir, view, mut visual) = open_reply(cx, THREE_BLOCKS);

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_block_copy_labels(1)),
        ["Copy python code", "Copy rust code", "Copy code"]
    );
    focus_message(&mut visual, 1);
    for code in [
        "print(\"top\")",
        "fn listed() {}",
        "quoted line\n  indented",
    ] {
        keys(&mut visual, "tab");
        activate_focused(&mut visual);
        assert_eq!(clipboard_text(&mut visual).as_deref(), Some(code));
    }
}

#[gpui::test]
async fn the_menu_of_a_message_with_one_block_offers_copy_code(cx: &mut TestAppContext) {
    let (_data_dir, view, mut visual) = open_reply(cx, ONE_BLOCK);

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_copy(1)),
        Some(CodeCopy::One)
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    // Retry, Copy, then Copy code.
    choose_from_menu(&mut visual, 3);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("ls -la"));
    assert!(!menu_is_open(&mut visual));
}

#[gpui::test]
async fn the_menu_of_a_message_with_several_blocks_lists_each_in_a_submenu(
    cx: &mut TestAppContext,
) {
    let (_data_dir, view, mut visual) = open_reply(cx, THREE_BLOCKS);

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_copy(1)),
        Some(CodeCopy::Each(vec![
            "1 · python · 1 line".to_owned(),
            "2 · rust · 1 line".to_owned(),
            "3 · 2 lines".to_owned(),
        ]))
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    keys(&mut visual, "down down down right down enter");
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("fn listed() {}")
    );
    assert!(!menu_is_open(&mut visual));
    let body = bounds_of(&mut visual, leak(body_selector(1)));
    let copied = copied_bounds(&mut visual).expect("the chosen block's Copy shows a check");
    assert!(body.contains(&copied.center()), "{copied:?} in {body:?}");
}

#[gpui::test]
async fn the_menu_of_a_message_without_code_offers_no_copy_code(cx: &mut TestAppContext) {
    let (_data_dir, view, mut visual) = open_reply(cx, "Answer");

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_copy(1)),
        None
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    // Retry, Copy, then Edit.
    choose_from_menu(&mut visual, 3);
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("Answer")
    );
}

#[gpui::test]
async fn copied_shows_after_a_block_copy_and_after_a_message_copy(cx: &mut TestAppContext) {
    let (_data_dir, _view, mut visual) = open_reply(cx, ONE_BLOCK);
    let body = bounds_of(&mut visual, leak(body_selector(1)));
    assert_eq!(copied_bounds(&mut visual), None);

    focus_message(&mut visual, 1);
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    let copied = copied_bounds(&mut visual).expect("block Copy shows a check");
    assert!(body.contains(&copied.center()), "in the block's header");
    wait_out_feedback(&mut visual);
    assert_eq!(
        copied_bounds(&mut visual),
        None,
        "the check goes after a while"
    );

    click(&mut visual, leak(copy_selector(1)));
    let copied = copied_bounds(&mut visual).expect("message Copy shows a check");
    assert!(
        copied.top() >= body.bottom(),
        "in the action row under the text"
    );
    wait_out_feedback(&mut visual);
    assert_eq!(copied_bounds(&mut visual), None);

    focus_message(&mut visual, 1);
    keys(&mut visual, "c");
    assert!(
        copied_bounds(&mut visual).is_some_and(|copied| copied.top() >= body.bottom()),
        "the C key shows the check on message Copy"
    );
}
