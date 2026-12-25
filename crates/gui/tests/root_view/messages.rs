//! A message row: keys, fork, unsaved replies, headers and layout, the action pill and the
//! message menu.

use std::sync::Arc;
use std::time::Duration;

use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    COMPOSER_SELECTOR, DOCK_SELECTOR, DRAFT_SELECTOR, EDIT_CANCEL_SELECTOR, EDIT_SAVE_SELECTOR,
    EDITOR_SELECTOR, MESSAGE_COLUMN_SELECTOR, MESSAGE_LIST_SELECTOR, MessageHeader,
    PORTRAIT_VIEWER_FAILURE_SELECTOR, PORTRAIT_VIEWER_SELECTOR, SAVE_UNSAVED_SELECTOR,
    STOP_SELECTOR, UNSAVED_DRAFT_SELECTOR, body_selector, copy_selector, edit_selector,
    fork_selector, header_portrait_selector, message_selector, raw_toggle_selector,
    reasoning_body_selector, retry_row_selector, shown_actions_selector,
};
use adamantine_gui::composer_chips::{ChipKind, SAMPLING_CHIP_SELECTOR};
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_storage::db::Database;
use gpui::{
    Entity, Image, ImageFormat, Modifiers, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use tokio::runtime::Runtime;

use crate::support::*;

#[gpui::test]
async fn message_actions_are_reachable_by_tab_and_enter(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );
    // The row's controls come in reading order: the actions in the header, then the reasoning
    // above the reply.
    focus_message(&mut visual, 1);
    tab(&mut visual, REPLY_ACTION_STOPS + 1);
    activate_focused(&mut visual);
    assert!(reasoning_open(&view, &visual, 1));
    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());
    focus_message(&mut visual, 1);
    tab(&mut visual, 2);
    activate_focused(&mut visual);
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("The **answer**.")
    );
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some(THINKING_REPLY)
    );
    keys(&mut visual, "escape");
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));

    focus_message(&mut visual, 1);
    tab(&mut visual, REPLY_ACTION_STOPS);
    activate_focused(&mut visual);
    assert_eq!(raw_text(&view, &visual, 1).as_deref(), Some(THINKING_REPLY));
}

fn clipboard_text(visual: &mut VisualTestContext) -> Option<String> {
    visual.read_from_clipboard().and_then(|item| item.text())
}

#[gpui::test]
async fn a_focused_message_takes_the_branch_retry_copy_and_edit_keys(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");

    focus_message(&mut visual, 1);
    keys(&mut visual, "r");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);

    focus_message(&mut visual, 1);
    keys(&mut visual, "left");
    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);
    keys(&mut visual, "left");
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello", "first answer"],
        "there is no branch before the first"
    );
    keys(&mut visual, "right");
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello", "second answer"],
        "the message keeps the focus across a branch switch"
    );

    keys(&mut visual, "c");
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("second answer")
    );

    keys(&mut visual, "e");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("second answer")
    );
    keys(&mut visual, "left");
    type_text(&mut visual, "recf");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("second answerecfr"),
        "in the editor those keys move the caret and type"
    );
    assert_eq!(
        open_id(&view, &visual).as_ref(),
        Some(&id),
        "nothing forked"
    );
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(completion_prompts(&runtime, &server).len(), 2);
    assert_eq!(stored_messages(&id).len(), 3);
}

fn owned(messages: &[(Role, &str)]) -> Vec<(Role, String)> {
    messages
        .iter()
        .map(|(role, text)| (*role, (*text).to_owned()))
        .collect()
}

/// Waits until a session other than `original` is open and returns its id.
fn wait_for_fork(view: &Entity<AppView>, visual: &mut VisualTestContext, original: &str) -> String {
    wait_until(visual, |visual| {
        open_id(view, visual).is_some_and(|open| open != original)
    });
    open_id(view, visual).expect("a session is open")
}

#[gpui::test]
async fn f_on_a_focused_message_forks_the_session_up_to_it_and_opens_the_fork(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);

    focus_message(&mut visual, 1);
    keys(&mut visual, "f");
    let fork = wait_for_fork(&view, &mut visual, &id);

    let name = format!("{CHAT_NAME} (fork)");
    assert_eq!(chat_shows(&view, &visual), Some((name.clone(), 2)));
    assert_eq!(listed_names(&view, &visual), [name, CHAT_NAME.to_owned()]);
    assert_eq!(shown_messages(&view, &visual), owned(&FOUR_MESSAGES[..2]));
    assert_eq!(stored_messages(&fork), owned(&FOUR_MESSAGES[..2]));
    assert_eq!(stored_messages(&id), owned(&FOUR_MESSAGES));

    forget_clipboard(&mut visual);
    keys(&mut visual, "down c");
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("Question"),
        "the message list of the fork has the focus"
    );
}

#[gpui::test]
async fn forking_waits_for_the_database_off_the_ui_thread_and_adds_one_fork_at_a_time(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);
    focus_message(&mut visual, 1);
    let (release, holder) = hold_write_lock();

    press_unsettled(&mut visual, "f f");
    assert_eq!(
        open_id(&view, &visual),
        Some(id.clone()),
        "the view answers while the fork waits for the write lock"
    );
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    let fork = wait_for_fork(&view, &mut visual, &id);

    assert_eq!(stored_sessions().len(), 2);

    focus_message(&mut visual, 0);
    keys(&mut visual, "f");
    wait_for_fork(&view, &mut visual, &fork);
    assert_eq!(
        listed_names(&view, &visual)[0],
        format!("{CHAT_NAME} (fork) (fork)")
    );
}

#[gpui::test]
async fn a_messages_action_pill_and_menu_both_fork_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);

    hover(&mut visual, leak(message_selector(2)));
    click(&mut visual, leak(fork_selector(2)));
    let from_button = wait_for_fork(&view, &mut visual, &id);
    assert_eq!(stored_messages(&from_button), owned(&FOUR_MESSAGES[..3]));

    click_row(&mut visual, &id);
    focus_message(&mut visual, 0);
    keys(&mut visual, "shift-f10");
    // A user message's entries are Copy, Edit, Fork and Raw.
    choose_from_menu(&mut visual, 3);
    let from_menu = wait_for_fork(&view, &mut visual, &id);
    assert_eq!(stored_messages(&from_menu), owned(&FOUR_MESSAGES[..1]));
}

#[gpui::test]
async fn a_reply_that_cannot_be_stored_stays_on_screen_marked_unsaved_until_a_retry(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(
        &runtime,
        &server,
        &["Words already read", "A stored answer"],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.execute_batch(
        "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
    )
    .expect("the trigger is created");

    send_message(&view, &mut visual, "Hello");

    let error = chat_error(&view, &visual).expect("the failure is shown");
    assert!(error.contains("injected reply failure"), "{error}");
    assert_eq!(draft(&view, &visual).as_deref(), Some("Words already read"));
    assert!(chat_value(&view, &visual, |chat, _| chat.is_draft_unsaved()));
    assert!(rendered(&mut visual, UNSAVED_DRAFT_SELECTOR).is_some());
    assert_eq!(stored_messages(&id), [(Role::User, "Hello".to_owned())]);

    db.execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    submit(&mut visual, "/retry");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(draft(&view, &visual), None);
    assert_eq!(rendered(&mut visual, UNSAVED_DRAFT_SELECTOR), None);
    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "A stored answer".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_reply_that_cannot_be_stored_is_saved_as_it_was_read_with_save(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["Words already read"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.execute_batch(
        "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
    )
    .expect("the trigger is created");
    send_message(&view, &mut visual, "Hello");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_draft_unsaved()));

    let first_error = chat_error(&view, &visual);
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| {
        chat_error(&view, visual) != first_error
    });
    let error = chat_error(&view, &visual).expect("the failed save is shown");
    assert!(error.starts_with("The reply could not be saved"), "{error}");
    assert!(error.contains("injected reply failure"), "{error}");
    assert_eq!(draft(&view, &visual).as_deref(), Some("Words already read"));
    assert!(rendered(&mut visual, SAVE_UNSAVED_SELECTOR).is_some());

    db.execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| draft(&view, visual).is_none());

    let stored = [
        (Role::User, "Hello".to_owned()),
        (Role::Assistant, "Words already read".to_owned()),
    ];
    assert_eq!(stored_messages(&id), stored);
    wait_until(&mut visual, |visual| {
        shown_messages(&view, visual) == stored
    });
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, UNSAVED_DRAFT_SELECTOR), None);
    let completions = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .count();
    assert_eq!(completions, 1, "the model is not asked again");
}

#[gpui::test]
async fn a_fork_that_cannot_be_stored_is_reported_under_the_messages(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &FOUR_MESSAGES);
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
        .execute_batch(
            "CREATE TRIGGER refuse_forks BEFORE INSERT ON sessions
             BEGIN SELECT RAISE(ABORT, 'injected fork failure'); END;",
        )
        .expect("the trigger is created");

    focus_message(&mut visual, 1);
    keys(&mut visual, "f");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("The session could not be forked: "),
        "{error}"
    );
    assert!(error.contains("injected fork failure"), "{error}");
    assert_eq!(open_id(&view, &visual), Some(id));
    assert_eq!(stored_sessions().len(), 1);
}

#[gpui::test]
async fn retry_is_not_a_key_of_a_user_message(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );

    focus_message(&mut visual, 0);
    keys(&mut visual, "r");

    assert!(!is_generating(&view, &visual));
    assert!(completion_prompts(&runtime, &server).is_empty());
    assert_eq!(stored_messages(&id).len(), 2);
    keys(&mut visual, "c");
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Question"));
}

fn header_of(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> MessageHeader {
    chat_value(view, visual, |chat, cx| chat.message_header(index, cx))
        .unwrap_or_else(|| panic!("row {index} has a header"))
}

#[gpui::test]
async fn message_headers_name_the_author_and_say_when_the_message_was_sent(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(
        &["Ada Lovelace"],
        Some("Charles"),
        &[(Role::Assistant, None), (Role::User, None)],
    );
    let (view, visual) = open_visual_app_with(cx, startup);
    let sent = adamantine_app::message_header::sent_label(SENT_AT);

    let reply = header_of(&view, &visual, 0);
    assert_eq!(
        (reply.name.as_str(), reply.sent_at.as_ref()),
        ("Ada Lovelace", Some(&sent))
    );
    assert!(sent.starts_with("2020-03-04 "), "{sent}");
    let question = header_of(&view, &visual, 1);
    assert_eq!(
        (question.name.as_str(), question.sent_at.as_ref()),
        ("Charles", Some(&sent))
    );
}

#[gpui::test]
async fn the_chat_pane_has_no_title_header_and_messages_start_at_its_top(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(&["Ada Lovelace"], None, &[(Role::Assistant, None)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let portrait = bounds_of(&mut visual, leak(header_portrait_selector(0)));

    assert_eq!(
        list.top(),
        chat.top(),
        "nothing is drawn above the messages"
    );
    assert_eq!(portrait.top() - chat.top(), px(16.));
    assert_eq!(portrait.left() - column.left(), px(20.));
}

#[gpui::test]
async fn the_message_rows_and_the_dock_share_one_centered_column(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);
    visual.simulate_resize(size(px(1600.), px(800.)));
    visual.run_until_parked();

    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);
    let dock = bounds_of(&mut visual, DOCK_SELECTOR);

    assert_near(
        column.size.width,
        (chat.size.width.as_f32() - 4.) * 0.6,
        "Medium is 60% of the pane inside the list's focus ring",
    );
    assert_near(
        column.left() - chat.left(),
        (chat.right() - column.right()).as_f32(),
        "centered",
    );
    assert_near(
        dock.size.width,
        column.size.width.as_f32(),
        "the dock matches the column",
    );
}

/// A chat of a reply taller than its portrait, then a one-line message of the user and of the
/// character.
fn open_framed_chat(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (view, visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::Assistant, "one\ntwo\nthree\nfour"),
            (Role::User, "Words"),
            (Role::Assistant, "Words"),
        ],
    );
    (view, visual)
}

#[gpui::test]
async fn a_message_puts_its_portrait_beside_the_name_time_and_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);

    let [portrait, name, time] = header_bounds(&mut visual, 2);
    let text = body_text_bounds(&mut visual, 2);

    assert_eq!(portrait.size, size(px(64.), px(96.)));
    assert_near(
        portrait.left() - column.left(),
        20.,
        "the lane's side padding",
    );
    assert_near(name.top() - portrait.top(), 0., "the rows are top aligned");
    assert_near(name.left() - portrait.right(), 12., "portrait to column");
    assert_near(time.left() - name.right(), 8., "name to time");
    assert_near(text.left() - name.left(), 0., "the text starts the column");
    assert_near(
        text.right() - column.right(),
        -20.,
        "the column fills the lane",
    );
    assert_near(text.top() - name.bottom(), 4., "header to text");
    assert_near(name.size.height, 19., "the 14 px name");
    assert_near(time.size.height, 16., "the 12 px time");
    assert_near(text.size.height, 20., "one line of 15 px text");
}

#[gpui::test]
async fn a_users_message_mirrors_the_row_and_hangs_its_text_at_the_right(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);

    let [portrait, name, time] = header_bounds(&mut visual, 1);
    let text = body_text_bounds(&mut visual, 1);

    assert_near(
        column.right() - portrait.right(),
        20.,
        "the lane's side padding",
    );
    assert_near(portrait.left() - name.right(), 12., "column to portrait");
    assert_near(name.left() - time.right(), 8., "time to name");
    assert_near(text.right() - name.right(), 0., "the text ends the column");
    assert_near(text.top() - name.bottom(), 4., "header to text");
    assert!(
        text.size.width < column.size.width / 2.,
        "a short text takes no more than its own width: {text:?} {column:?}"
    );
}

#[gpui::test]
async fn messages_are_24_pixels_apart_under_the_taller_of_portrait_and_text(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);

    let [first, ..] = header_bounds(&mut visual, 0);
    let first_text = body_text_bounds(&mut visual, 0);
    let [second, ..] = header_bounds(&mut visual, 1);
    let second_text = body_text_bounds(&mut visual, 1);
    let [third, ..] = header_bounds(&mut visual, 2);

    assert!(
        first_text.bottom() > first.bottom(),
        "{first_text:?} {first:?}"
    );
    assert_near(second.top() - first_text.bottom(), 24., "under a tall text");
    assert!(second_text.bottom() < second.bottom(), "{second_text:?}");
    assert_near(third.top() - second.bottom(), 24., "under a portrait");
}

#[gpui::test]
async fn a_messages_action_pill_ends_its_header_opposite_the_time(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_framed_chat(cx);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);

    for index in [1, 2] {
        hover(&mut visual, leak(message_selector(index)));
        let [_, name, time] = header_bounds(&mut visual, index);
        let text = body_text_bounds(&mut visual, index);
        let pill = bounds_of(&mut visual, leak(shown_actions_selector(index)));

        assert!(pill.bottom() <= text.top(), "{pill:?} {text:?}");
        assert!(pill.top() <= name.top(), "{pill:?} {name:?}");
        if index == 1 {
            assert_near(
                pill.left() - column.left(),
                20.,
                "the user's pill starts the lane",
            );
            assert!(pill.right() < time.left(), "{pill:?} {time:?}");
        } else {
            assert_near(column.right() - pill.right(), 20., "the pill ends the lane");
            assert!(pill.left() > time.right(), "{pill:?} {time:?}");
        }

        hover(&mut visual, leak(copy_selector(index)));
        assert_eq!(rows_showing_actions(&mut visual, 3), [index]);
    }
}

#[gpui::test]
async fn a_table_in_the_users_message_keeps_the_width_of_the_column(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let table = "| first column | second column |\n|---|---|\n| a | b |";
    let quoted = "> | first column | second column |\n> |---|---|\n> | a | b |";
    let html = "<table><tr><td>first column</td><td>second column</td></tr></table>";
    let wrapped_html =
        "<div>\n<TABLE><tr><td>first column</td><td>second column</td></tr></TABLE>\n</div>";
    let tables = [table, quoted, html, wrapped_html];
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &tables.map(|text| (Role::User, text)),
    );
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);

    for index in 0..tables.len() {
        let [portrait, ..] = header_bounds(&mut visual, index);
        let text = body_text_bounds(&mut visual, index);

        assert_near(
            portrait.left() - text.right(),
            12.,
            "the text ends the column",
        );
        assert!(
            text.size.width > column.size.width / 2.,
            "message {index} is squeezed: {text:?}"
        );
    }
}

#[gpui::test]
async fn a_long_paragraph_of_the_user_wraps_clear_of_the_replies_portraits(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let paragraph = "word ".repeat(80);
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, &paragraph), (Role::Assistant, &paragraph)],
    );
    let [_, name, _] = header_bounds(&mut visual, 0);

    let mine = body_text_bounds(&mut visual, 0);
    let reply = body_text_bounds(&mut visual, 1);

    assert!(mine.size.height > px(40.), "the paragraph wraps: {mine:?}");
    assert_near(
        mine.left() - reply.left(),
        0.,
        "the text starts where the reply's does",
    );
    assert_near(mine.right() - name.right(), 0., "the text ends the column");
}

#[gpui::test]
async fn a_link_in_the_users_message_opens_where_its_block_hangs_at_the_right(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "[a link of my own](https://example.com/mine)")],
    );
    let text = body_text_bounds(&mut visual, 0);

    visual.simulate_click(
        point(text.right() - px(4.), text.center().y),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/mine")
    );
}

#[gpui::test]
async fn a_link_on_a_shorter_line_of_the_users_message_opens_at_the_left_of_its_block(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(
            Role::User,
            "a first line that is much longer than the second\n[mine](https://example.com/mine)",
        )],
    );
    // Wide enough for the first line to fit the 60% column whole.
    visual.simulate_resize(size(px(1600.), px(800.)));
    visual.run_until_parked();
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let [_, name, _] = header_bounds(&mut visual, 0);
    let text = body_text_bounds(&mut visual, 0);
    assert_near(text.right() - name.right(), 0., "the block ends the column");
    assert!(
        text.size.width < chat.size.width / 2.,
        "the block takes no more than its longest line: {text:?} {chat:?}"
    );
    assert_near(text.size.height, 41., "two lines of 15 px text");

    visual.simulate_click(
        point(text.left() + px(4.), text.bottom() - text.size.height / 4.),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/mine")
    );
}

#[gpui::test]
async fn headers_use_the_pictures_of_the_character_and_the_persona(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = store_cast_session(
        &["Ada Lovelace"],
        Some("Charles"),
        &[(Role::Assistant, None), (Role::User, None)],
    );
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    db.set_character_picture(&character_id("Ada Lovelace"), picture)
        .expect("the character picture is stored");
    let character = db
        .load_character_picture(&character_id("Ada Lovelace"))
        .expect("the picture is read");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        header_of(&view, &visual, 0)
            .picture
            .map(|picture| picture.bytes.clone()),
        character
    );
    assert!(
        header_of(&view, &visual, 1).picture.is_none(),
        "a persona without a picture gets a monogram"
    );

    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        db.set_persona_picture(&persona_id("Charles"), picture)
            .expect("the persona picture is stored");
    });
    click_row(&mut visual, &id);

    assert!(header_of(&view, &visual, 1).picture.is_some());
}

#[gpui::test]
async fn a_pictured_portrait_opens_the_whole_picture_and_a_monogram_opens_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(
        &["Ada Lovelace"],
        Some("Charles"),
        &[(Role::Assistant, None), (Role::User, None)],
    );
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    db.set_character_picture(&character_id("Ada Lovelace"), picture)
        .expect("the character picture is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click(&mut visual, leak(header_portrait_selector(1)));
    assert_eq!(rendered(&mut visual, PORTRAIT_VIEWER_SELECTOR), None);

    click(&mut visual, leak(header_portrait_selector(0)));
    let shown = bounds_of(&mut visual, PORTRAIT_VIEWER_SELECTOR);
    let window = visual.update(|window, _| window.viewport_size());
    assert!(
        shown.size.width > px(64.),
        "{shown:?} is bigger than the tile"
    );
    assert!(
        shown.size.width <= window.width * 0.85 && shown.size.height <= window.height * 0.85,
        "{shown:?} fits in the window {window:?}"
    );

    keys(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, PORTRAIT_VIEWER_SELECTOR), None);
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    assert!(
        visual.update(|window, cx| chat.read(cx).portrait_focused(0, window)),
        "the portrait takes the focus back"
    );
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, PORTRAIT_VIEWER_SELECTOR).is_some());
}

#[gpui::test]
async fn a_picture_is_decoded_whole_only_while_its_viewer_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(&["Ada Lovelace"], None, &[(Role::Assistant, None)]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.set_character_picture(&character_id("Ada Lovelace"), ADA_PICTURE)
        .expect("the character picture is stored");
    drop(db);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    // gpui knows a decoded picture by its bytes.
    let picture = Arc::new(Image::from_bytes(ImageFormat::Png, ADA_PICTURE.to_vec()));
    let decoded_whole =
        |visual: &mut VisualTestContext| visual.update(|_, cx| picture.is_asset_cached(cx));
    assert!(!decoded_whole(&mut visual), "a tile needs only a thumbnail");

    click(&mut visual, leak(header_portrait_selector(0)));
    assert!(decoded_whole(&mut visual));

    keys(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, PORTRAIT_VIEWER_SELECTOR), None);
    assert!(!decoded_whole(&mut visual), "closing the viewer drops it");
}

#[gpui::test]
async fn a_portrait_with_damaged_pixels_opens_at_its_shape_and_the_reason_is_shown_and_logged_once(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(&["Ada Lovelace"], None, &[(Role::Assistant, None)]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    // Cut off where its pixels start, the picture never decodes, so its tile never loads.
    let pixels = ADA_PICTURE
        .windows(4)
        .position(|tag| tag == b"IDAT")
        .expect("the picture has pixels");
    db.set_character_picture(&character_id("Ada Lovelace"), &ADA_PICTURE[..pixels + 4])
        .expect("the character picture is stored");
    drop(db);
    let (logged, _guard) = capture_log_messages();
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    click(&mut visual, leak(header_portrait_selector(0)));

    let shown = bounds_of(&mut visual, PORTRAIT_VIEWER_SELECTOR).size;
    assert!(
        (shown.width - shown.height * 2.).abs() < px(1.),
        "{shown:?} has the shape of a 4 by 2 picture"
    );
    let failure = bounds_of(&mut visual, PORTRAIT_VIEWER_FAILURE_SELECTOR).size;
    assert!(
        failure.width <= shown.width && failure.height <= shown.height,
        "{failure:?} fits in the room of the picture, {shown:?}"
    );
    keys(&mut visual, "escape");
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, PORTRAIT_VIEWER_FAILURE_SELECTOR).is_some());
    let logged = logged.lock().expect("the log is not poisoned");
    let unreadable = logged
        .iter()
        .filter(|message| *message == "chat_view.portrait_unreadable");
    assert_eq!(unreadable.count(), 1, "{logged:?}");
}

#[gpui::test]
async fn each_speaker_of_a_group_chat_is_named_over_their_messages_and_an_unsigned_reply_by_position_0(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(
        &["Ada Lovelace", "Bob Builder"],
        None,
        &[
            (Role::User, None),
            (Role::Assistant, Some("Bob Builder")),
            (Role::Assistant, Some("Ada Lovelace")),
            (Role::Assistant, None),
            (Role::System, None),
        ],
    );
    let (view, visual) = open_visual_app_with(cx, startup);

    let names: Vec<String> = (0..5)
        .map(|index| header_of(&view, &visual, index).name)
        .collect();

    assert_eq!(
        names,
        [
            "You",
            "Bob Builder",
            "Ada Lovelace",
            "Ada Lovelace",
            "System"
        ]
    );
}

#[gpui::test]
async fn a_replys_buttons_stay_put_as_it_ends_and_those_that_wait_say_so(cx: &mut TestAppContext) {
    a_replys_buttons_stay_put_as_it_ends_and_those_that_wait_say_so_at(cx, WIDE);
}

#[gpui::test]
async fn a_replys_buttons_stay_put_as_it_ends_and_those_that_wait_say_so_in_the_narrowest_window(
    cx: &mut TestAppContext,
) {
    a_replys_buttons_stay_put_as_it_ends_and_those_that_wait_say_so_at(cx, NARROWEST);
}

fn a_replys_buttons_stay_put_as_it_ends_and_those_that_wait_say_so_at(
    cx: &mut TestAppContext,
    window: (f32, f32),
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    resize(&mut visual, window);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    let buttons = [
        retry_row_selector,
        copy_selector,
        edit_selector,
        fork_selector,
        raw_toggle_selector,
    ]
    .map(|selector| leak(selector(1)));
    hover(&mut visual, DRAFT_SELECTOR);
    let streaming = buttons.map(|button| bounds_of(&mut visual, button));

    hover(&mut visual, leak(raw_toggle_selector(1)));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, "Wait for the reply, or press Esc to stop it.").is_some());

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    hover(&mut visual, leak(message_selector(1)));
    assert_eq!(
        buttons.map(|button| bounds_of(&mut visual, button)),
        streaming
    );
}

#[gpui::test]
async fn the_streaming_row_is_headed_by_the_character(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (startup, _) = store_cast_session(&["Ada Lovelace"], None, &[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();

    assert_eq!(header_of(&view, &visual, 0).name, "You");
    let draft = header_of(&view, &visual, 1);
    assert_eq!((draft.name.as_str(), draft.sent_at), ("Ada Lovelace", None));
    assert!(rendered(&mut visual, leak(header_portrait_selector(1))).is_some());
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn the_action_pill_follows_a_scroll_under_a_still_pointer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let tall = (0..40)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, &tall),
            (Role::Assistant, &tall),
            (Role::User, &tall),
        ],
    );
    let list = rendered(&mut visual, MESSAGE_LIST_SELECTOR).expect("the message list renders");
    let pointer = list.center();
    let scroll = |visual: &mut VisualTestContext, delta_y: f32| {
        visual.simulate_event(ScrollEvent {
            position: pointer,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    };
    scroll(&mut visual, 100_000.);
    visual.simulate_mouse_move(pointer, None, Modifiers::none());
    visual.run_until_parked();
    let at_top = rows_showing_actions(&mut visual, 3);
    assert_eq!(
        at_top.len(),
        1,
        "the row under the pointer shows its actions"
    );

    scroll(&mut visual, -100_000.);

    let at_bottom = rows_showing_actions(&mut visual, 3);
    assert_eq!(at_bottom.len(), 1);
    assert_ne!(
        at_bottom, at_top,
        "the row scrolled under the pointer shows its actions"
    );
}

#[gpui::test]
async fn the_action_pill_shows_on_hover_and_while_the_message_has_the_focus(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());

    hover(&mut visual, leak(message_selector(1)));
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    let text = body_text_bounds(&mut visual, 1);
    let actions = rendered(&mut visual, leak(shown_actions_selector(1))).expect("shown");
    assert!(
        actions.bottom() <= text.top(),
        "the actions are in the header over the reply"
    );
    hover(&mut visual, leak(message_selector(0)));
    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
    hover(&mut visual, COMPOSER_SELECTOR);
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());

    focus_message(&mut visual, 1);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    keys(&mut visual, "up");
    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
    keys(&mut visual, "tab");
    assert_eq!(
        rows_showing_actions(&mut visual, 2),
        [0],
        "the row keeps its actions while one of them has the focus"
    );
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());
}

#[gpui::test]
async fn the_streaming_row_shows_its_action_on_hover_and_focus_and_keeps_the_focus_once_stored(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();
    assert_eq!(rows_showing_actions(&mut visual, 2), Vec::<usize>::new());

    hover(&mut visual, DRAFT_SELECTOR);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    click(&mut visual, leak(copy_selector(1)));
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Partial"));
    hover(&mut visual, COMPOSER_SELECTOR);

    focus_message(&mut visual, 1);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    keys(&mut visual, "c");
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Partial"));
    keys(&mut visual, "tab");

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    assert_eq!(
        rows_showing_actions(&mut visual, 2),
        [1],
        "the stored reply takes over the focus of the streaming row"
    );
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    activate_focused(&mut visual);
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("Partial"),
        "the focused Copy button is still focused once the reply is stored"
    );
    keys(&mut visual, "e");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
}

#[gpui::test]
async fn when_the_focused_row_goes_away_the_message_list_takes_the_focus(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    assert_eq!(rows_showing_actions(&mut visual, 2), [1]);

    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();
    keys(&mut visual, "down");

    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
}

fn forget_clipboard(visual: &mut VisualTestContext) {
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
}

#[gpui::test]
async fn shift_f10_and_the_menu_key_open_the_focused_messages_menu_and_closing_it_returns_the_focus(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );

    // A reply's entries are Retry, Copy, Edit, Fork and Raw.
    for opener in ["shift-f10", "menu"] {
        focus_message(&mut visual, 1);
        forget_clipboard(&mut visual);
        keys(&mut visual, opener);
        choose_from_menu(&mut visual, 2);
        assert_eq!(
            clipboard_text(&mut visual).as_deref(),
            Some("Answer"),
            "{opener}"
        );
        assert!(!menu_is_open(&mut visual));
        forget_clipboard(&mut visual);
        keys(&mut visual, "c");
        assert_eq!(
            clipboard_text(&mut visual).as_deref(),
            Some("Answer"),
            "the message has the focus again after {opener}"
        );
    }

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 5);
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.raw_text(1, cx)).as_deref(),
        Some("Answer")
    );

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 3);
    type_text(&mut visual, "!");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)).as_deref(),
        Some("Answer!"),
        "choosing Edit leaves the focus in the editor"
    );
}

#[gpui::test]
async fn a_message_menu_offers_the_branches_it_can_move_to(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");
    focus_message(&mut visual, 1);
    keys(&mut visual, "r");
    wait_for_idle_chat(&view, &mut visual);
    focus_message(&mut visual, 1);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello", "second answer"],
        "on the first branch the disabled Previous branch is passed over"
    );
}

#[gpui::test]
async fn a_menu_opened_by_key_sits_at_its_row_under_the_not_sent_line(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages = [
        (Role::User, "Before"),
        (Role::Summary, "Earlier."),
        (Role::User, "After"),
    ];
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);

    for index in [1, 2] {
        focus_message(&mut visual, index);
        draw_again(&mut visual);
        keys(&mut visual, "shift-f10");
        let row = rendered(&mut visual, leak(message_selector(index))).expect("the row is drawn");
        let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("the menu is open");
        assert!(
            (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
            "row {index}: menu {menu:?}, row {row:?}"
        );
        keys(&mut visual, "escape");
    }
}

#[gpui::test]
async fn the_menu_opens_where_it_was_asked_for(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages: Vec<(Role, String)> = (0..30)
        .map(|number| (Role::User, format!("message {number}")))
        .collect();
    let messages: Vec<(Role, &str)> = messages
        .iter()
        .map(|(role, text)| (*role, text.as_str()))
        .collect();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);

    focus_message(&mut visual, 29);
    for _ in 0..4 {
        keys(&mut visual, "up");
    }
    draw_again(&mut visual);
    keys(&mut visual, "shift-f10");
    let row = rendered(&mut visual, leak(message_selector(25))).expect("the row is drawn");
    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("the menu is open");
    assert!(
        (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
        "a menu opened by key sits at its row in a scrolled list: menu {menu:?}, row {row:?}"
    );
    keys(&mut visual, "escape");
    assert!(!menu_is_open(&mut visual));

    let position = rendered(&mut visual, leak(body_selector(26)))
        .expect("the message is drawn")
        .center();
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    right_click_at(&mut visual, position);
    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("right-click opens the menu");
    assert!(
        (menu.top() - position.y).abs() < px(2.) && (menu.left() - position.x).abs() < px(2.),
        "a menu opened by right-click sits at the pointer: menu {menu:?}, pointer {position:?}"
    );
    // The menu hangs to the right of the pointer, so the next message can still be
    // right-clicked near its left edge.
    let next = rendered(&mut visual, leak(body_selector(27))).expect("the message is drawn");
    right_click_at(&mut visual, point(next.left() + px(4.), next.center().y));
    // A user message's entries are Copy, Edit, Fork and Raw.
    choose_from_menu(&mut visual, 1);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("message 27"));
    keys(&mut visual, "e");
    assert_eq!(
        composer_text(&view, &visual),
        "message 27",
        "the right-clicked message has the focus once the menu closes"
    );
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing_in_composer()));
}

#[gpui::test]
async fn the_menu_keys_work_from_a_message_button_and_leave_text_fields_alone(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "tab tab");

    keys(&mut visual, "shift-f10");
    assert!(menu_is_open(&mut visual));
    keys(&mut visual, "escape");
    activate_focused(&mut visual);
    assert_eq!(
        clipboard_text(&mut visual).as_deref(),
        Some("Answer"),
        "Escape gives the focus back to the Copy button"
    );

    activate_window(&mut visual);
    keys(&mut visual, "shift-f10");
    visual.deactivate_window();
    visual.run_until_parked();
    assert!(
        menu_is_open(&mut visual),
        "another window being active changes nothing"
    );
    activate_window(&mut visual);
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    assert!(
        !menu_is_open(&mut visual),
        "a menu does not stay open once the focus has left it"
    );

    focus_message(&mut visual, 1);
    keys(&mut visual, "e");
    draw_again(&mut visual);
    for opener in ["shift-f10", "menu"] {
        keys(&mut visual, opener);
        assert!(!menu_is_open(&mut visual), "{opener} in the editor");
    }
    let editor = rendered(&mut visual, EDITOR_SELECTOR).expect("the editor is drawn");
    right_click_at(&mut visual, editor.center());
    assert!(!menu_is_open(&mut visual), "right-click in the editor");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
}

#[gpui::test]
async fn escape_closes_a_streaming_messages_menu_before_it_stops_the_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();
    focus_message(&mut visual, 1);

    // The streaming reply's only entry is Copy, which a second Down wraps around to.
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Partial"));

    keys(&mut visual, "shift-f10");
    keys(&mut visual, "escape");
    assert!(!menu_is_open(&mut visual));
    assert!(
        rendered(&mut visual, STOP_SELECTOR).is_some(),
        "the reply is still streaming"
    );

    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Go", "Partial"]);
}

#[gpui::test]
async fn the_menu_of_a_row_that_goes_away_closes_and_leaves_the_list_focused(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    assert!(menu_is_open(&mut visual));

    // Stopped without a key or a click, either of which would reach the menu first.
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    chat.update(&mut visual, |chat, _| chat.stop_generation());
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    assert!(!menu_is_open(&mut visual));
    keys(&mut visual, "down");
    assert_eq!(rows_showing_actions(&mut visual, 2), [0]);
}

#[gpui::test]
async fn the_command_drawer_takes_the_keys_of_a_focused_message_and_escape_closes_it_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    activate_window(&mut visual);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    forget_clipboard(&mut visual);

    open_drawer_with_keys(&view, &mut visual);
    keys(&mut visual, "shift-f10");
    type_into_focus(&mut visual, "c");
    assert!(!menu_is_open(&mut visual));
    assert_eq!(clipboard_text(&mut visual), None, "nothing was copied");
    assert!(drawer_commands(&view, &visual).contains(&"/clear"));

    keys(&mut visual, "escape");
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert!(
        rendered(&mut visual, STOP_SELECTOR).is_some(),
        "the first Escape only closes the drawer"
    );
    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    focus_message(&mut visual, 1);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert!(!is_generating(&view, &visual));
}

#[gpui::test]
async fn an_open_message_menu_gives_way_to_the_command_drawer_and_to_a_chip_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    activate_window(&mut visual);

    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    open_drawer_with_keys(&view, &mut visual);
    assert!(!menu_is_open(&mut visual));
    type_into_focus(&mut visual, "ret");
    assert_eq!(drawer_commands(&view, &visual), ["/retry"]);
    keys(&mut visual, "escape");
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));

    focus_message(&mut visual, 1);
    keys(&mut visual, "shift-f10");
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    assert!(!menu_is_open(&mut visual));
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    forget_clipboard(&mut visual);
    type_into_focus(&mut visual, "c");
    assert_eq!(clipboard_text(&mut visual), None, "nothing was copied");
    keys(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(!menu_is_open(&mut visual));
}

#[gpui::test]
async fn an_open_chip_menu_gives_way_to_the_command_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(
        &mut visual,
        adamantine_gui::chat_view::CHOOSE_CHARACTER_SELECTOR,
    );
    assert!(replacement_open(&view, &visual));
    assert!(rendered(&mut visual, leak(character_option(BOB_NAME))).is_some());

    open_drawer_with_keys(&view, &mut visual);

    assert_eq!(open_menu(&view, &visual), None);
    assert!(!replacement_open(&view, &visual));
    assert!(rendered(&mut visual, leak(character_option(BOB_NAME))).is_none());
    type_into_focus(&mut visual, "ret");
    assert_eq!(drawer_commands(&view, &visual), ["/retry"]);
}

#[gpui::test]
async fn a_right_clicked_message_takes_over_from_the_command_drawer_and_a_chip_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    activate_window(&mut visual);

    open_drawer_with_keys(&view, &mut visual);
    right_click(&mut visual, leak(body_selector(0)));
    assert!(!drawer_open(&view, &visual));
    choose_from_menu(&mut visual, 1);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Question"));

    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    forget_clipboard(&mut visual);
    right_click(&mut visual, leak(body_selector(0)));
    assert_eq!(open_menu(&view, &visual), None);
    choose_from_menu(&mut visual, 1);
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("Question"));
}

#[gpui::test]
async fn keyboard_message_cursor_keeps_its_row_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages = vec![(Role::User, "A message to navigate"); 40];
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("down");
    visual.run_until_parked();
    let viewport = rendered(&mut visual, MESSAGE_LIST_SELECTOR).expect("messages are visible");
    let first = rendered(&mut visual, leak(message_selector(0))).expect("first message is drawn");
    assert!(first.top() >= viewport.top() && first.bottom() <= viewport.bottom());
    visual.simulate_keystrokes(&"down ".repeat(39));
    visual.run_until_parked();
    let last = rendered(&mut visual, leak(message_selector(39))).expect("last message is drawn");
    assert!(last.top() >= viewport.top() && last.bottom() <= viewport.bottom());
}

const WRAPPING_REPLY: &str = "A reply that is long enough to wrap onto several lines of the message column, \
    so that a font size or a line height that differs from the message text changes how many \
    lines it takes and where each of them ends. And then it goes on for a good while longer, \
    so that it runs to a fourth line and past it, which is more than the editor of a message \
    that is a line or two could tell apart.";

#[gpui::test]
async fn the_row_editor_opens_over_the_message_text_without_moving_anything(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Question"),
            (Role::Assistant, WRAPPING_REPLY),
            (Role::User, "Follow-up"),
        ],
    );
    let text = body_text_bounds(&mut visual, 1);
    let row = bounds_of(&mut visual, leak(message_selector(1)));
    let next = bounds_of(&mut visual, leak(message_selector(2)));

    click(&mut visual, leak(edit_selector(1)));
    draw_again(&mut visual);

    let editor = bounds_of(&mut visual, EDITOR_SELECTOR);
    let editor_padding = px(4.);
    assert_near(
        editor.origin.x + editor_padding,
        text.origin.x.into(),
        "the editor text's left edge",
    );
    assert_near(
        editor.origin.y,
        text.origin.y.into(),
        "the editor text's top",
    );
    assert_near(
        editor.size.width - editor_padding * 2.,
        text.size.width.into(),
        "the width the editor text wraps in",
    );
    assert_near(
        editor.size.height,
        text.size.height.into(),
        "the editor's height",
    );
    assert_near(
        bounds_of(&mut visual, leak(message_selector(1)))
            .size
            .height,
        row.size.height.into(),
        "the row's height",
    );
    assert_near(
        bounds_of(&mut visual, leak(message_selector(2))).origin.y,
        next.origin.y.into(),
        "where the next row starts",
    );
}

#[gpui::test]
async fn the_pill_of_a_row_being_edited_offers_save_and_cancel_and_stays_shown(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    click(&mut visual, leak(edit_selector(1)));
    draw_again(&mut visual);
    // The pointer is nowhere over the row, and the focus is in the editor.
    visual.simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
    draw_again(&mut visual);

    assert!(rendered(&mut visual, leak(shown_actions_selector(1))).is_some());
    assert!(rendered(&mut visual, EDIT_SAVE_SELECTOR).is_some());
    assert!(rendered(&mut visual, EDIT_CANCEL_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, leak(edit_selector(1))), None);

    click(&mut visual, EDIT_CANCEL_SELECTOR);
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert_eq!(rendered(&mut visual, EDIT_SAVE_SELECTOR), None);
}

#[gpui::test]
async fn keyboard_message_cursor_keeps_its_row_in_view_under_the_not_sent_divider(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let tall = "A line of a long message\n".repeat(12);
    let mut messages = vec![(Role::User, "Before"), (Role::Summary, "Earlier.")];
    messages.extend(vec![(Role::User, tall.as_str()); 6]);
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.unsent_count()),
        1,
        "the divider is drawn over the first row"
    );
    let viewport = rendered(&mut visual, MESSAGE_LIST_SELECTOR).expect("messages are visible");

    focus_message(&mut visual, 2);
    for index in 3..messages.len() {
        keys(&mut visual, "down");
        draw_again(&mut visual);
        let row = rendered(&mut visual, leak(message_selector(index))).expect("the row is drawn");
        assert!(
            row.top() >= viewport.top() && row.top() < viewport.bottom(),
            "the row {index} the cursor moved to starts in view: row {row:?}, viewport {viewport:?}"
        );
    }
}
