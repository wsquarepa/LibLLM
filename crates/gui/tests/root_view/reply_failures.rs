//! A reply that fails: what is kept of it, what the line over the composer says, and where Retry
//! and Continue go from there.

use std::ops::ControlFlow;
use std::time::Duration;

use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{
    AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_COPY_SELECTOR, FEEDBACK_REPORT_SELECTOR,
};
use adamantine_gui::chat_view::{
    CHAT_ERROR_SELECTOR, COMPOSER_CARD_SELECTOR, EDIT_IS_OPEN, FAILURE_SETTINGS_SELECTOR,
    MESSAGE_LIST_SELECTOR, RETRY_SELECTOR, SAVE_UNSAVED_SELECTOR, SEND_SELECTOR,
    UNSAVED_DRAFT_SELECTOR, edit_selector, previous_selector, retry_row_selector,
};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR};
use adamantine_gui::copy_feedback::COPIED_SELECTOR;
use adamantine_gui::sidebar::row_selector;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, answer_quit_signal};
use adamantine_storage::db::Database;
use gpui::{
    Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::Root;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::message_edits::{edit_row, two_chats};
use crate::message_search::jump_to_first_hit;
use crate::support::*;

const SERVER_ERROR: &str =
    "data: {\"error\":{\"code\":500,\"message\":\"Model disconnected\"}}\n\n";

/// A backend whose first completion streams `partial` and then `ending`, and whose later ones are
/// `replies`, one each.
fn backend_that_fails_once(
    runtime: &Runtime,
    partial: &str,
    ending: &str,
    replies: &[&str],
) -> MockServer {
    let server = start_mock_backend(runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_line(partial) + ending))
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_replies(runtime, &server, replies);
    server
}

/// Has the database refuse every reply from now on.
pub(crate) fn refuse_replies() {
    stored_database()
        .execute_batch(
            "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
             BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
        )
        .expect("the trigger is created");
}

fn shown_failure(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_error(view, visual).expect("the failure is shown")
}

#[gpui::test]
async fn a_reply_that_breaks_off_is_kept_with_the_reason_and_retry_makes_a_sibling_of_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for (ending, reason) in [
        (
            SERVER_ERROR,
            "The server stopped with an error: Model disconnected.",
        ),
        ("", "was lost before the reply ended"),
    ] {
        let server = backend_that_fails_once(&runtime, "Half a", ending, &["Whole answer"]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);

        send_message(&view, &mut visual, "Hello");

        let partial = [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ];
        assert_eq!(stored_messages(&id), partial, "{reason}");
        assert_eq!(shown_messages(&view, &visual), partial);
        let shown = shown_failure(&view, &visual);
        assert!(shown.contains(reason), "{shown}");
        assert!(!shown.contains("Could not reach"), "{shown}");

        click(&mut visual, RETRY_SELECTOR);
        wait_for_idle_chat(&view, &mut visual);

        assert_eq!(shown_texts(&view, &visual), ["Hello", "Whole answer"]);
        assert_eq!(
            branch_labels(&view, &visual),
            [None, Some("2/2".to_owned())]
        );
        assert_eq!(chat_error(&view, &visual), None);
    }
}

#[gpui::test]
async fn the_composer_has_the_keyboard_after_retry_is_pressed_by_key(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &["Whole answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    send_message(&view, &mut visual, "Hello");

    press(&mut visual, "shift-tab");
    activate_focused(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello", "Whole answer"]);
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn a_failed_continue_keeps_both_parts_and_retry_continues_from_them(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, " a time", SERVER_ERROR, &[" there was"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Tell a story"), (Role::Assistant, "Once upon")],
    );

    submit(&mut visual, "/continue");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "Once upon a time"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "Once upon a time there was"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("3/3".to_owned())]
    );
}

#[gpui::test]
async fn a_members_reply_that_breaks_off_is_kept_under_their_name_and_retry_asks_them_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &["Whole", "More"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        GroupSetup::default(),
        &[],
        None,
    );

    send_message(&view, &mut visual, "Hello both");

    assert_eq!(shown_texts(&view, &visual), ["Hello both", "Half a"]);
    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);
    let shown = shown_failure(&view, &visual);
    assert!(shown.contains("Model disconnected"), "{shown}");

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello both", "Whole"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);

    submit(&mut visual, "/continue");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello both", "WholeMore"]);
}

#[gpui::test]
async fn a_members_reply_that_cannot_be_stored_keeps_their_name(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Half a");
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        GroupSetup::default(),
        &[],
        None,
    );
    refuse_replies();

    send_message(&view, &mut visual, "Hello both");

    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    let header = chat_value(&view, &visual, |chat, cx| chat.message_header(1, cx));
    assert_eq!(header.expect("the reply has a header").name, ADA);
}

#[gpui::test]
async fn a_partial_reply_that_cannot_be_stored_is_offered_to_save(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &[]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    refuse_replies();

    send_message(&view, &mut visual, "Hello");

    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    let shown = shown_failure(&view, &visual);
    for said in ["injected reply failure", "Model disconnected"] {
        assert!(shown.contains(said), "{shown}");
    }
    // The one Save is the error line's, under the reply that is marked, and the line asks for no
    // new reply.
    let marker = bounds_of(&mut visual, UNSAVED_DRAFT_SELECTOR);
    let save = bounds_of(&mut visual, SAVE_UNSAVED_SELECTOR);
    assert!(save.top() >= marker.bottom(), "{save:?} {marker:?}");
    assert_eq!(rendered(&mut visual, RETRY_SELECTOR), None);
    stored_database()
        .execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| draft(&view, visual).is_none());

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ]
    );
}

/// Runs one task at a time until the chat shows the stored reply to its one message, and checks
/// after each that the reply is drawn, which stands in for every frame a user could see.
fn assert_drawn_until_stored(view: &Entity<AppView>, visual: &mut VisualTestContext, reply: &str) {
    for _ in 0..WAIT_STEPS {
        let (drawn, stored) = chat_value(view, visual, |chat, cx| {
            let stored = chat.messages().iter().all(|it| it.node_id.is_some());
            let drawn = chat
                .rendered_draft_text(cx)
                .or_else(|| chat.rendered_text(1, cx));
            (drawn, stored && chat.messages().len() == 2)
        });
        let drawn = drawn.expect("the row is drawn");
        assert_eq!(drawn.trim_end(), reply, "stored: {stored}");
        if !visual.executor().tick() {
            if stored {
                return;
            }
            std::thread::sleep(WAIT_STEP);
        }
    }
    panic!("the reply was not stored within {WAIT_STEPS} steps");
}

#[gpui::test]
async fn a_long_reply_stays_drawn_while_it_is_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    // Longer than the markdown view parses before the next frame.
    let reply = "word ".repeat(1000).trim_end().to_owned();
    for saved_by_hand in [true, false] {
        let stream = ScriptedStream::start(&runtime, vec![phase(&[&reply])]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
        type_message(&mut visual, "Hello");
        press_enter(&mut visual);
        wait_for_draft(&view, &mut visual, &reply);

        if saved_by_hand {
            refuse_replies();
            stream.release();
            wait_for_idle_chat(&view, &mut visual);
            stored_database()
                .execute_batch("DROP TRIGGER refuse_replies;")
                .expect("the trigger is dropped");
            click_without_running_tasks(&mut visual, SAVE_UNSAVED_SELECTOR);
        } else {
            stream.release();
        }

        assert_drawn_until_stored(&view, &mut visual, &reply);
    }
}

/// Presses Save and then Enter while another writer holds the write lock, whose `writes` land just
/// before the Save's.
fn save_and_press_enter(visual: &mut VisualTestContext, writes: &str) {
    let (release, holder) = hold_write_lock_then(writes.to_owned());
    click_unsettled(visual, SAVE_UNSAVED_SELECTOR);
    press_enter(visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
}

#[gpui::test]
async fn enter_while_a_reply_is_saved_costs_neither_the_reply_nor_the_message(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &["Whole"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    refuse_replies();
    send_message(&view, &mut visual, "Hello");
    type_message(&mut visual, "And then");

    save_and_press_enter(
        &mut visual,
        "DROP TRIGGER refuse_replies;
         CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'refused again'); END;",
    );
    wait_until(&mut visual, |visual| {
        chat_error(&view, visual).is_some_and(|shown| shown.contains("refused again"))
    });
    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    assert_eq!(composer_text(&view, &visual), "And then");

    // The other writer's message takes the id that comes next.
    save_and_press_enter(
        &mut visual,
        "DROP TRIGGER refuse_replies;
         INSERT INTO messages (id, session_id, parent_id, role, content, timestamp)
         SELECT COUNT(*), session_id, 0, 'system', 'Elsewhere', timestamp FROM messages;",
    );
    wait_until(&mut visual, |visual| draft(&view, visual).is_none());
    settle_stored_work(&mut visual);
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    let tree = stored_session(&id).tree;
    let branch: Vec<_> = tree
        .branch_path()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert_eq!(branch, ["Hello", "Half a", "And then", "Whole"]);
}

#[gpui::test]
async fn what_a_save_holds_back_says_so_and_keeps_its_text(cx: &mut TestAppContext) {
    const WAITS: &str = "Wait for the reply to be saved.";
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &[]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );
    refuse_replies();
    send_message(&view, &mut visual, "More");
    let note = |visual: &mut VisualTestContext| {
        chat_value(&view, visual, |chat, _| chat.note().map(str::to_owned))
    };
    let editor =
        |visual: &VisualTestContext| chat_value(&view, visual, |chat, cx| chat.editor_text(cx));
    let send_button = bounds_of(&mut visual, SEND_SELECTOR);

    let save_button = bounds_of(&mut visual, SAVE_UNSAVED_SELECTOR);

    let (release, holder) = hold_write_lock_then("DROP TRIGGER refuse_replies;".to_owned());
    click_unsettled(&mut visual, SAVE_UNSAVED_SELECTOR);
    assert_eq!(bounds_of(&mut visual, SAVE_UNSAVED_SELECTOR), save_button);
    for typed in ["And then", "/retry", "/continue"] {
        paste_into_composer(&mut visual, typed);
        assert_refused(&view, &mut visual, WAITS);
        press_unsettled(&mut visual, &["backspace"].repeat(typed.len()).join(" "));
    }
    assert_eq!(bounds_of(&mut visual, SEND_SELECTOR), send_button);
    assert_eq!(note(&mut visual), None);
    click_unsettled(&mut visual, leak(retry_row_selector(1)));
    assert_eq!(note(&mut visual).as_deref(), Some(WAITS));
    click_unsettled(&mut visual, leak(edit_selector(1)));
    visual.simulate_input(" there");
    press_enter(&mut visual);
    assert_eq!(note(&mut visual).as_deref(), Some(WAITS));
    assert_eq!(editor(&visual).as_deref(), Some("Hi there"));
    click_unsettled(&mut visual, leak(edit_selector(0)));
    assert_eq!(
        note(&mut visual).as_deref(),
        Some("Save or cancel the open edit first.")
    );

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| draft(&view, visual).is_none());
    settle_stored_work(&mut visual);
    assert_eq!(
        stored_messages(&id).last(),
        Some(&(Role::Assistant, "Half a".to_owned()))
    );
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(editor(&visual), None);
    assert_eq!(shown_texts(&view, &visual), ["Hello", "Hi there"]);
}

#[gpui::test]
async fn a_stopped_server_is_named_once_in_plain_words(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let unused = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("port is bound");
    let address = unused.local_addr().expect("local address").to_string();
    drop(unused);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("http://ann:hunter2@{address}/v1"), &[]);

    send_message(&view, &mut visual, "Anyone home?");

    let shown = shown_failure(&view, &visual);
    assert!(
        shown.starts_with("Could not reach the server: nothing is running at http://"),
        "{shown}"
    );
    assert_eq!(shown.matches(&address).count(), 1, "{shown}");
    for raw in ["os error", "tcp", "client error", "hunter2"] {
        assert!(!shown.contains(raw), "{raw:?} is in {shown:?}");
    }
}

#[gpui::test]
async fn a_failure_the_connection_settings_set_right_opens_them_from_its_line(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let unused = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("port is bound");
    let address = unused.local_addr().expect("local address").to_string();
    drop(unused);
    cx.executor().allow_parking();
    for window in [NARROWEST, WIDE] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _) = open_chat(cx, &format!("http://{address}/v1"), &[]);
        resize(&mut visual, window);
        let composer = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);

        send_message(&view, &mut visual, "Anyone home?");
        draw_again(&mut visual);

        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), composer);
        let reason = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
        let settings = bounds_of(&mut visual, FAILURE_SETTINGS_SELECTOR);
        let retry = bounds_of(&mut visual, RETRY_SELECTOR);
        assert!(
            composer.left() <= reason.left()
                && reason.right() <= settings.left()
                && settings.right() <= retry.left()
                && retry.right() <= composer.right(),
            "{window:?} {reason:?} {settings:?} {retry:?} {composer:?}"
        );

        click(&mut visual, FAILURE_SETTINGS_SELECTOR);

        let shown = settings_modal(&view, &visual)
            .read_with(&visual, |settings, cx| settings.breadcrumb(cx));
        assert_eq!(shown, "Settings / Connection");
    }
}

#[gpui::test]
async fn open_settings_is_an_icon_where_its_label_would_leave_the_reason_no_room(
    cx: &mut TestAppContext,
) {
    const LEAST_WORDS: Pixels = px(100.);
    let _data_dir = isolated_data_dir();
    cx.executor().allow_parking();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    send_message(&view, &mut visual, "Anyone home?");

    let widths = [WIDE, NARROWEST].map(|window| {
        resize(&mut visual, window);
        let reason = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
        let details = bounds_of(&mut visual, leak(format!("{CHAT_ERROR_SELECTOR}-details")));
        assert!(
            details.left() - reason.left() >= LEAST_WORDS,
            "{window:?} {reason:?} {details:?}"
        );
        assert!(
            spoken(&mut visual, "Button")
                .iter()
                .any(|(name, _)| name == "Open Settings"),
            "{window:?}"
        );
        let settings = bounds_of(&mut visual, FAILURE_SETTINGS_SELECTOR);
        let retry = bounds_of(&mut visual, RETRY_SELECTOR);
        assert_eq!(settings.size.height, retry.size.height, "{window:?}");
        settings.size.width
    });

    let [labelled, icon] = widths;
    assert!(labelled > icon * 2., "{widths:?}");
}

#[gpui::test]
async fn a_failure_no_setting_sets_right_offers_only_retry(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);

    send_message(&view, &mut visual, "Anyone home?");

    let shown = shown_failure(&view, &visual);
    assert!(shown.contains("HTTP status 503"), "{shown}");
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, FAILURE_SETTINGS_SELECTOR), None);
}

#[gpui::test]
async fn a_reply_that_starts_and_fails_moves_nothing_and_its_reason_covers_none_of_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    let long = ["A line of the reply."; 60].join("\n\n");
    for window in [(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (1200., 800.)] {
        let stream = ScriptedStream::failing(&runtime, vec![vec![long.clone()]]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        let composer = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);

        type_message(&mut visual, "Go on");
        press_enter(&mut visual);
        wait_for_draft(&view, &mut visual, &long);
        draw_again(&mut visual);

        assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), composer);

        stream.release();
        wait_for_idle_chat(&view, &mut visual);
        draw_again(&mut visual);

        assert_eq!(shown_texts(&view, &visual).len(), 6, "the partial is kept");
        assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), composer);
        let reply = body_text_bounds(&mut visual, 5);
        let reason = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
        let retry = bounds_of(&mut visual, RETRY_SELECTOR);
        for shown in [reason, retry] {
            assert!(shown.top() >= reply.bottom(), "{shown:?} covers {reply:?}");
            assert!(shown.bottom() <= composer.top(), "{shown:?} {composer:?}");
        }
        assert!(retry.left() >= reason.right(), "{retry:?} {reason:?}");
        assert!(retry.right() <= composer.right(), "{retry:?} {composer:?}");
    }
}

#[gpui::test]
async fn an_error_raised_while_a_reply_is_written_is_shown_at_once(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
        .execute_batch(
            "CREATE TRIGGER refuse_forks BEFORE INSERT ON sessions
             BEGIN SELECT RAISE(ABORT, 'injected fork failure'); END;",
        )
        .expect("the trigger is created");
    type_message(&mut visual, "Go on");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");

    focus_message(&mut visual, 1);
    keys(&mut visual, "f");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert!(rendered(&mut visual, CHAT_ERROR_SELECTOR).is_some());
    assert!(is_generating(&view, &visual));
}

#[gpui::test]
async fn details_scrolls_the_raw_error_under_the_words_and_copies_both(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    let trace = "frame of the server, ".repeat(100);
    let body = &format!(
        "{{\"error\":{{\"code\":500,\"message\":\"Out of memory\"}},\"trace\":\"{trace}\"}}"
    );
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string(body),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    send_message(&view, &mut visual, "Hello");
    let shown = shown_failure(&view, &visual);
    assert!(!shown.contains("\"code\""), "{shown}");

    click(&mut visual, CHAT_ERROR_DETAILS_SELECTOR);

    assert_report_text(
        &feedback,
        "What went wrong",
        &[&shown, "API returned 500", body],
    );
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    draw_again(&mut visual);
    let copy = bounds_of(&mut visual, FEEDBACK_REPORT_COPY_SELECTOR);
    let text = bounds_of(&mut visual, FEEDBACK_REPORT_SELECTOR);
    assert!(text.bottom() > copy.top(), "{text:?} needs scrolling");
    assert!(copy.bottom() < px(MIN_WINDOW_HEIGHT), "{copy:?}");
    visual.simulate_event(ScrollEvent {
        position: copy.origin - point(px(40.), px(40.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-9000.))),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
    let end = bounds_of(&mut visual, FEEDBACK_REPORT_SELECTOR).bottom();
    assert!(end <= copy.top(), "{end:?} over {copy:?}");
    let copy = bounds_of(&mut visual, FEEDBACK_REPORT_COPY_SELECTOR);
    click(&mut visual, FEEDBACK_REPORT_COPY_SELECTOR);
    assert!(
        rendered(&mut visual, COPIED_SELECTOR).is_some(),
        "Copy shows its check"
    );
    assert_eq!(bounds_of(&mut visual, FEEDBACK_REPORT_COPY_SELECTOR), copy);
    let copied = visual
        .read_from_clipboard()
        .and_then(|item| item.text())
        .expect("the report is copied");
    assert!(copied.contains(&shown) && copied.contains(body), "{copied}");
}

#[gpui::test]
async fn the_reason_goes_with_the_branch_it_is_about(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &[]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    settle_stored_work(&mut visual);
    shown_failure(&view, &visual);
    assert_eq!(shown_texts(&view, &visual), ["Question", "Half a"]);

    click(&mut visual, leak(previous_selector(1)));
    settle_stored_work(&mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Question", "Old answer"]);
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn closing_the_window_stores_what_arrived_of_the_reply_before_the_close_backup(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");

    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    let kept = [
        (Role::User, "Hello".to_owned()),
        (Role::Assistant, "Half a".to_owned()),
    ];
    assert_eq!(stored_messages(&id), kept);
    let point = indexed_points_newest_first().remove(0);
    let data_dir = adamantine_config::data_dir();
    adamantine_backup::restore::restore_to_point(&data_dir, &point, None, None)
        .expect("the close backup is restored");
    assert_eq!(stored_messages(&id), kept, "the backup holds the reply");
}

#[gpui::test]
async fn closing_the_window_waits_for_the_reply_of_the_session_just_left(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Other", 0), ("Busy", 0)]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    click_row(&mut visual, &ids[0]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));

    assert!(!visual.simulate_close(), "the window waits for the reply");
    for _ in 0..50 {
        visual.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "the window waits");
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert_eq!(
        stored_messages(&ids[1]),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ]
    );
}

#[gpui::test]
async fn a_quit_from_the_platform_stores_what_arrived_of_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");

    cx.quit();

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ]
    );
}

/// The second close closes the window while the write lock still holds back what the first one had
/// asked to store.
#[gpui::test]
async fn a_second_close_right_after_the_first_still_stores_what_arrived_of_the_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");
    let (release, holder) = hold_write_lock();
    assert!(!visual.simulate_close(), "the window waits for the reply");
    visual.run_until_parked();
    assert!(visual.simulate_close(), "asking again closes at once");

    let releasing = std::thread::spawn(move || {
        std::thread::sleep(gpui::SHUTDOWN_TIMEOUT / 4);
        release.send(()).expect("the lock holder is waiting");
    });
    cx.quit();

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ]
    );
    releasing.join().expect("the lock is let go");
    holder.join().expect("the lock holder ends");
}

#[gpui::test]
async fn a_reply_that_cannot_be_stored_on_closing_keeps_the_window_open_with_save(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");
    refuse_replies();
    open_settings(&mut visual);

    assert!(!visual.simulate_close(), "the window waits for the reply");
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });

    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "the window stays");
    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    assert!(shown_failure(&view, &visual).contains("injected reply failure"));
    assert!(rendered(&mut visual, SAVE_UNSAVED_SELECTOR).is_some());
    let asked = last_question(&feedback);
    assert!(asked.starts_with("The reply in \""), "{asked}");
    assert!(
        asked.ends_with("\" is not saved. Closing discards it."),
        "{asked}"
    );

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn a_quit_signal_closes_over_a_reply_that_cannot_be_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");
    refuse_replies();
    let window = visual.windows()[0]
        .downcast::<Root>()
        .expect("the window shows the app");

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, ControlFlow::Continue(()));
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn leaving_a_reply_that_is_not_stored_for_another_session_asks_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Half a");
    cx.executor().allow_parking();
    for saved_before in [false, true] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = seeded_startup(&[("Other", 0), ("Open", 0)]);
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
        refuse_replies();
        send_message(&view, &mut visual, "Hello");

        let (release, holder) = hold_write_lock();
        if saved_before {
            click_unsettled(&mut visual, SAVE_UNSAVED_SELECTOR);
        }
        click_unsettled(&mut visual, leak(row_selector(&ids[0])));
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
        settle_stored_work(&mut visual);

        let kept = Some("Half a".to_owned());
        assert_eq!(draft(&view, &visual), kept, "{saved_before}");
        click(&mut visual, CONFIRM_CANCEL_SELECTOR);
        assert_eq!(draft(&view, &visual), kept);
        assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[1]));

        click_row(&mut visual, &ids[0]);
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        settle_stored_work(&mut visual);
        assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[0]));
        assert_eq!(draft(&view, &visual), None);
    }
}

#[gpui::test]
async fn what_a_turn_left_for_another_session_cannot_store_is_in_a_report(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for (title, text) in [
        ("A reply is not saved", "Half a"),
        ("A message was not sent", "Hello"),
    ] {
        let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
        let _data_dir = isolated_data_dir();
        let (startup, ids) = seeded_startup(&[("Other", 0), ("Busy", 0)]);
        let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
        type_message(&mut visual, "Hello");
        let (release, holder) = if text == "Half a" {
            press_enter(&mut visual);
            wait_for_draft(&view, &mut visual, text);
            hold_write_lock_then(refusing_message(text))
        } else {
            let held = hold_write_lock_then(refusing_message(text));
            press_enter(&mut visual);
            held
        };
        click_unsettled(&mut visual, leak(row_selector(&ids[0])));
        wait_until(&mut visual, |visual| {
            open_id(&view, visual).as_ref() == Some(&ids[0])
        });
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");

        wait_until(&mut visual, |visual| {
            rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
        });
        // A toast takes its clicks once it has finished appearing.
        advance_feedback_clock(&visual, Duration::from_secs(1));
        click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
        assert_report_text(&feedback, title, &["injected message failure", text]);
        assert_toast_stays(&mut visual);
        assert_eq!(chat_error(&view, &visual), None);
    }
}

#[gpui::test]
async fn an_unsaved_reply_that_something_else_takes_the_place_of_is_in_a_report(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Half a");
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for way in ["next message", "/retry", "branch switch", "hit"] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = two_chats();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
        visual.simulate_resize(size(px(1200.), px(1200.)));
        refuse_replies();
        send_message(&view, &mut visual, "Hello");
        assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));

        match way {
            "next message" => submit(&mut visual, "And then"),
            "/retry" => submit(&mut visual, "/retry"),
            "branch switch" => click(&mut visual, leak(previous_selector(1))),
            _ => jump_to_first_hit(&mut visual, "another"),
        }

        wait_until(&mut visual, |visual| {
            rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
        });
        assert_eq!(toast_count(&mut visual), 1, "{way}");
        // A toast takes its clicks once it has finished appearing.
        advance_feedback_clock(&visual, Duration::from_secs(1));
        click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
        assert_report_text(&feedback, "A reply is not saved", &["Half a"]);
        assert_toast_stays(&mut visual);
    }
}

#[gpui::test]
async fn a_reply_cut_short_by_the_next_request_that_cannot_be_stored_is_in_a_report(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    refuse_replies();
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");

    submit(&mut visual, "/retry");

    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some() && is_generating(&view, visual)
    });
    assert_eq!(chat_error(&view, &visual), None);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(&feedback, "A reply is not saved", &["Half a"]);
}

#[gpui::test]
async fn a_reply_keeps_its_row_and_save_when_the_request_waiting_behind_it_is_refused(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
    refuse_replies();
    type_message(&mut visual, "Hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half a");
    let (release, holder) = hold_write_lock();
    submit(&mut visual, "/retry");

    edit_row(&mut visual, 1, ", edited");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        chat_note(&view, visual).as_deref() == Some(EDIT_IS_OPEN)
    });

    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    assert!(rendered(&mut visual, SAVE_UNSAVED_SELECTOR).is_some());
    assert!(shown_failure(&view, &visual).contains("injected reply failure"));
    assert!(feedback.borrow().is_empty(), "{:?}", feedback.borrow());
}

#[gpui::test]
async fn deleting_the_open_session_says_nothing_of_what_it_had_not_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Half a");
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for unsaved in ["reply", "edit"] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
        if unsaved == "reply" {
            refuse_replies();
            send_message(&view, &mut visual, "Hello");
            assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
        } else {
            edit_row(&mut visual, 1, ", edited");
        }

        ask_to_delete(&view, &mut visual, &ids[1]);
        feedback.borrow_mut().clear();
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        wait_until(&mut visual, |visual| {
            open_id(&view, visual).as_ref() == Some(&ids[0])
        });

        assert!(feedback.borrow().is_empty(), "{unsaved}: {feedback:?}");
        assert_eq!(draft(&view, &visual), None);
    }
}

#[gpui::test]
async fn a_refused_edit_leaves_an_unsaved_reply_its_reason_and_closing_names_both(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Half a");
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &FOUR_MESSAGES);
    refuse_replies();
    send_message(&view, &mut visual, "Hello");
    let reason = shown_failure(&view, &visual);

    edit_row(&mut visual, 1, ", edited");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(shown_failure(&view, &visual), reason);
    assert!(rendered(&mut visual, SAVE_UNSAVED_SELECTOR).is_some());
    let note = chat_note(&view, &visual).expect("a note says why the edit is refused");
    assert!(note.contains("injected reply failure"), "{note}");

    assert!(!visual.simulate_close());
    let asked = last_question(&feedback);
    assert!(asked.starts_with("The edit in \""), "{asked}");
    assert!(asked.contains("The reply in \""), "{asked}");
    assert!(asked.ends_with("Closing discards them."), "{asked}");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}
