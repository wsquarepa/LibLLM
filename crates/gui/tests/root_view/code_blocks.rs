//! Code blocks: the header's Copy in a message and in a Library detail panel, the message
//! menu's Copy code, and the Copied feedback after a copy.

use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    CODE_BLOCK_GONE, MESSAGE_LIST_SELECTOR, body_selector, copy_selector, edit_selector,
};
use adamantine_gui::copy_feedback::{
    COPIED_SELECTOR, SHOWN_CODE_COPY_SELECTOR, code_block_header_selector,
    code_block_language_selector,
};
use adamantine_gui::detail_panel::DETAIL_SCROLLED_SELECTOR;
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::{
    DETAIL_SELECTOR as LIBRARY_DETAIL_SELECTOR,
    FIRST_MESSAGE_SELECTOR as LIBRARY_FIRST_MESSAGE_SELECTOR,
};
use gpui::{
    Bounds, ClipboardItem, Entity, Modifiers, MouseExitEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext, point, px,
};
use tempfile::TempDir;
use tokio::runtime::Runtime;

use crate::fake_servers::*;
use crate::support::*;

/// A block at the top level, one in a list item and a bare one in a block quote, whose
/// container indentation is not part of their code.
const THREE_BLOCKS: &str = "Top:\n\n```python\nprint(\"top\")\n```\n\n- In a list:\n\n  ```rust\n  fn listed() {}\n  ```\n\n> Quoted:\n>\n> ```\n> quoted line\n>   indented\n> ```";
const ONE_BLOCK: &str = "Run:\n\n```sh\nls -la\n```";
/// A fenced block above indented code and display math, which are not code blocks.
const FENCED_INDENTED_AND_MATH: &str =
    "```sh\nls -la\n```\n\nIndented:\n\n    indented line\n\nMath:\n\n$$\nx^2\n$$";
/// How long the check stays on a Copy button.
const FEEDBACK: Duration = Duration::from_secs(2);
/// More Tab presses than the Library has stops before its detail panel's text.
const LIBRARY_TAB_STOPS: usize = 12;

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

/// A plaintext start-up whose only card has `first_message`.
fn library_with_first_message(first_message: &str) -> Startup {
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let card = serde_json::json!({"name": "Coder", "description": "d", "first_mes": first_message});
    import_card(&db, &card.to_string());
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

#[gpui::test]
async fn a_blocks_header_names_only_a_language_its_fence_names(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let first_message = "```\nplain\n```\n\n```python\nnamed\n```";
    let startup = library_with_first_message(first_message);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let headers: Vec<_> = (0..first_message.len())
        .filter_map(|start| {
            let header = rendered(&mut visual, leak(code_block_header_selector(start)))?;
            let language = rendered(&mut visual, leak(code_block_language_selector(start)));
            Some((header, language))
        })
        .collect();

    let [(plain, None), (named, Some(language))] = headers[..] else {
        panic!("only the second block names a language: {headers:?}");
    };
    assert_eq!(plain.size.height, named.size.height);
    assert_eq!(plain.right(), named.right());
    assert_eq!(language.right(), named.right());
}

#[gpui::test]
async fn a_blocks_language_stays_at_the_right_of_its_copy(cx: &mut TestAppContext) {
    let (_data_dir, _view, mut visual) = open_reply(cx, ONE_BLOCK);
    let start = (0..ONE_BLOCK.len())
        .find(|&start| rendered(&mut visual, leak(code_block_header_selector(start))).is_some())
        .expect("the block has a header");
    let language = bounds_of(&mut visual, leak(code_block_language_selector(start)));

    focus_message(&mut visual, 1);
    tab(&mut visual, REPLY_ACTION_STOPS + 1);
    let copy = bounds_of(&mut visual, SHOWN_CODE_COPY_SELECTOR);
    activate_focused(&mut visual);
    let copied = copied_bounds(&mut visual).expect("block Copy shows a check");

    assert!(
        copy.right() <= language.left() && copied.right() <= language.left(),
        "{copy:?} {copied:?} {language:?}"
    );
    assert_eq!(
        bounds_of(&mut visual, leak(code_block_language_selector(start))),
        language
    );
    assert_eq!(bounds_of(&mut visual, SHOWN_CODE_COPY_SELECTOR), copy);
}

fn code_copy_shown(visual: &mut VisualTestContext) -> bool {
    rendered(visual, SHOWN_CODE_COPY_SELECTOR).is_some()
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
    tab(&mut visual, REPLY_ACTION_STOPS);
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

/// Two blocks of code with more between them than fits in a window, and a link after the second.
fn far_apart() -> String {
    let between = "Line\n\n".repeat(80);
    format!(
        "```sh\nfirst\n```\n\n{between}```sh\nsecond\n```\n\n{between}[link](https://example.com)"
    )
}

#[gpui::test]
async fn tab_scrolls_a_long_reply_to_the_copy_it_reaches(cx: &mut TestAppContext) {
    let (_data_dir, _view, mut visual) = open_reply(cx, &far_apart());
    focus_message(&mut visual, 1);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    for (key, code) in [("tab", "second"), ("shift-tab", "first")] {
        if code == "second" {
            tab(&mut visual, REPLY_ACTION_STOPS + 1);
        }
        keys(&mut visual, key);
        activate_focused(&mut visual);
        assert_eq!(clipboard_text(&mut visual).as_deref(), Some(code));
        let copied = copied_bounds(&mut visual).expect("the block's Copy shows a check");
        assert!(
            copied.top() >= list.top() && copied.bottom() <= list.bottom(),
            "{code}: {copied:?} in {list:?}"
        );
    }
}

#[gpui::test]
async fn tab_scrolls_a_detail_panel_to_the_copy_or_link_it_reaches(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = library_with_first_message(&far_apart());
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let view = bounds_of(&mut visual, DETAIL_SCROLLED_SELECTOR);

    press_until_focused(&mut visual, "tab", "Copy sh code");
    keys(&mut visual, "tab");
    let copy = bounds_of(&mut visual, SHOWN_CODE_COPY_SELECTOR);
    assert!(
        copy.top() >= view.top() && copy.bottom() <= view.bottom(),
        "{copy:?} in {view:?}"
    );

    press_until_focused(&mut visual, "tab", "link");
    // The link is the last line of the message.
    let message = bounds_of(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR);
    assert!(
        message.bottom() <= view.bottom() && message.bottom() > view.top(),
        "{message:?} in {view:?}"
    );
}

#[gpui::test]
async fn the_menu_of_a_message_with_one_block_offers_copy_code(cx: &mut TestAppContext) {
    let (_data_dir, view, mut visual) = open_reply(cx, ONE_BLOCK);

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_copy_labels(1)),
        ["Copy code"]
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
        chat_value(&view, &visual, |chat, _| chat.code_copy_labels(1)),
        ["1. python, 1 line", "2. rust, 1 line", "3. 2 lines"]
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
async fn only_a_fenced_block_has_a_header_and_a_copy_code_entry(cx: &mut TestAppContext) {
    let (_data_dir, view, mut visual) = open_reply(cx, FENCED_INDENTED_AND_MATH);

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_copy_labels(1)),
        ["Copy code"]
    );
    focus_message(&mut visual, 1);
    // Rendered markdown is the message with only line breaks added, so no block starts past
    // this bound.
    let headers: Vec<usize> = (0..FENCED_INDENTED_AND_MATH.len() * 2)
        .filter(|&start| rendered(&mut visual, leak(code_block_header_selector(start))).is_some())
        .collect();
    assert_eq!(
        headers,
        [0],
        "only the fenced block at the start has a header"
    );
    assert!(code_copy_shown(&mut visual));
    keys(&mut visual, "shift-f10");
    // Retry, Copy, then Copy code.
    choose_from_menu(&mut visual, 3);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("ls -la"));
}

#[gpui::test]
async fn the_menus_copy_code_copies_what_its_block_has_grown_to_since_the_menu_opened(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["```sh\nfirst"]), phase(&["\nsecond"])],
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "```sh\nfirst");

    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    stream.release();
    wait_for_draft(&view, &mut visual, "```sh\nfirst\nsecond");
    // Copy, then Copy code.
    choose_from_menu(&mut visual, 2);

    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("first\nsecond")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn choosing_the_copy_code_of_a_block_the_message_lost_says_so_and_copies_nothing(
    cx: &mut TestAppContext,
) {
    let (_data_dir, view, mut visual) = open_reply(cx, ONE_BLOCK);
    cx.write_to_clipboard(ClipboardItem::new_string("before".to_owned()));
    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");

    // The row is replaced under the open menu by one without the block.
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    let mut replaced = chat.read_with(&visual, |chat, _| chat.shown().cloned().expect("a session"));
    replaced.messages[1].text = "No code here".to_owned();
    visual.update(|window, cx| chat.update(cx, |chat, cx| chat.show(Some(replaced), window, cx)));
    assert!(menu_is_open(&mut visual));
    // Retry, Copy, then Copy code.
    choose_from_menu(&mut visual, 3);

    assert_eq!(chat_note(&view, &visual).as_deref(), Some(CODE_BLOCK_GONE));
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("before"));
    assert_eq!(copied_bounds(&mut visual), None);
}

#[gpui::test]
async fn the_menu_of_a_message_without_code_offers_no_copy_code(cx: &mut TestAppContext) {
    let (_data_dir, view, mut visual) = open_reply(cx, "Answer");

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.code_copy_labels(1)),
        Vec::<String>::new()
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
    tab(&mut visual, REPLY_ACTION_STOPS + 1);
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
        copied.bottom() <= body.top(),
        "in the action pill over the text"
    );
    wait_out_feedback(&mut visual);
    assert_eq!(copied_bounds(&mut visual), None);

    focus_message(&mut visual, 1);
    keys(&mut visual, "c");
    assert!(
        copied_bounds(&mut visual).is_some_and(|copied| copied.bottom() <= body.top()),
        "the C key shows the check on message Copy"
    );
}

#[gpui::test]
async fn the_message_copy_keeps_its_width_while_it_shows_its_check(cx: &mut TestAppContext) {
    let (_data_dir, _view, mut visual) = open_reply(cx, "Answer");
    focus_message(&mut visual, 1);
    let copy = bounds_of(&mut visual, leak(copy_selector(1)));
    let edit = bounds_of(&mut visual, leak(edit_selector(1)));

    click(&mut visual, leak(copy_selector(1)));

    assert!(copied_bounds(&mut visual).is_some(), "Copy shows its check");
    assert_eq!(bounds_of(&mut visual, leak(copy_selector(1))), copy);
    assert_eq!(bounds_of(&mut visual, leak(edit_selector(1))), edit);
}

#[gpui::test]
async fn a_detail_panel_blocks_copy_shows_on_focus_or_hover_and_copies_exactly_its_code(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = library_with_first_message(ONE_BLOCK);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    assert!(
        !code_copy_shown(&mut visual),
        "Copy is hidden until its block is hovered or focused"
    );

    let mut tabs = 0;
    while !code_copy_shown(&mut visual) {
        assert!(
            tabs < LIBRARY_TAB_STOPS,
            "Tab never reached the block's Copy"
        );
        keys(&mut visual, "tab");
        tabs += 1;
    }
    activate_focused(&mut visual);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("ls -la"));
    let panel = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("the detail panel shows");
    let copied = copied_bounds(&mut visual).expect("block Copy shows a check");
    assert!(panel.contains(&copied.center()), "{copied:?} in {panel:?}");
    wait_out_feedback(&mut visual);
    assert_eq!(copied_bounds(&mut visual), None);

    keys(&mut visual, "shift-tab");
    assert!(!code_copy_shown(&mut visual), "focus left the block");
    let message =
        rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).expect("the first message shows");
    // The code block ends the message, so its last pixels are the block's.
    let in_block = point(message.center().x, message.bottom() - px(8.));
    visual.simulate_mouse_move(in_block, None, Modifiers::none());
    visual.run_until_parked();
    assert!(
        code_copy_shown(&mut visual),
        "hovering the block shows Copy"
    );
    // "Run:" starts the message, above the block.
    let above_block = point(message.center().x, message.top() + px(4.));
    visual.simulate_mouse_move(above_block, None, Modifiers::none());
    visual.run_until_parked();
    assert!(
        !code_copy_shown(&mut visual),
        "the text around the block is not the block"
    );
}

#[gpui::test]
async fn a_detail_panel_blocks_copy_hides_when_the_pointer_leaves_the_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = library_with_first_message(ONE_BLOCK);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let message =
        rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).expect("the first message shows");
    // The code block ends the message, so its last pixels are the block's.
    let in_block = point(message.center().x, message.bottom() - px(8.));
    visual.simulate_mouse_move(in_block, None, Modifiers::none());
    visual.run_until_parked();
    assert!(
        code_copy_shown(&mut visual),
        "hovering the block shows Copy"
    );

    // Leaving the window sends no last move, only an exit.
    visual.simulate_event(MouseExitEvent {
        position: in_block,
        pressed_button: None,
        modifiers: Modifiers::none(),
    });
    visual.run_until_parked();

    assert!(
        !code_copy_shown(&mut visual),
        "Copy hides once the pointer has left the window"
    );
}

#[gpui::test]
async fn a_detail_panel_blocks_copy_follows_a_scroll_under_a_still_pointer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let lines = (0..80)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>();
    let first_message = format!("{}\n\n```sh\nls -la\n```", lines.join("\n\n"));
    let startup = library_with_first_message(&first_message);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let first = rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).expect("the message shows");
    let scroll = |visual: &mut VisualTestContext, at: Point<Pixels>, delta_y: f32| {
        visual.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    };
    // Where the block lies once the panel is scrolled to its end, found by scrolling there.
    let scrolling = point(first.center().x, first.top() + px(8.));
    scroll(&mut visual, scrolling, -100_000.);
    let header = (0..first_message.len() * 2)
        .find_map(|start| rendered(&mut visual, leak(code_block_header_selector(start))))
        .expect("the block's header shows once scrolled to");
    let pointer = point(header.center().x, header.center().y + px(8.));
    scroll(&mut visual, scrolling, 100_000.);
    visual.simulate_mouse_move(pointer, None, Modifiers::none());
    visual.run_until_parked();
    assert!(
        !code_copy_shown(&mut visual),
        "the block starts out of view"
    );

    scroll(&mut visual, pointer, -100_000.);
    assert!(
        code_copy_shown(&mut visual),
        "the block scrolled under the pointer shows Copy"
    );

    scroll(&mut visual, pointer, 100_000.);
    assert!(
        !code_copy_shown(&mut visual),
        "the block scrolled out from under the pointer hides Copy"
    );
}
