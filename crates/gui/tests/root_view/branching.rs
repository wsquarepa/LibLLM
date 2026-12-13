//! Retry, edit, branch switching, copy and display rules.

use adamantine_app::sessions_store::{self};
use adamantine_core::config::Config;
use adamantine_core::regex_rules::Target as RuleTarget;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    COMPOSER_EDIT_SELECTOR, RETRY_SELECTOR, SEND_SELECTOR, STOP_SELECTOR,
    branch_indicator_selector, copy_selector, edit_selector, next_selector, previous_selector,
    retry_row_selector,
};
use adamantine_gui::sidebar::LIBRARY_BUTTON_SELECTOR;
use adamantine_storage::db::Database;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::*;

/// Opens the editor of message `index`, in its row for a reply and in the composer for a user
/// message, and appends `addition` to its text.
fn open_editor_and_append(visual: &mut VisualTestContext, index: usize, addition: &str) {
    click(visual, leak(edit_selector(index)));
    visual.simulate_input(addition);
    visual.run_until_parked();
}

fn editing_in_composer(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_editing_in_composer())
}

#[gpui::test]
async fn retrying_a_reply_adds_a_second_one_shown_as_2_of_2_and_previous_shows_the_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");
    assert_eq!(branch_labels(&view, &visual), [None, None]);
    assert_eq!(
        rendered(&mut visual, leak(branch_indicator_selector(1))),
        None
    );

    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "second answer".to_owned())
        ]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert!(rendered(&mut visual, leak(branch_indicator_selector(1))).is_some());
    assert_eq!(stored_messages(&id).len(), 3, "the first reply is kept");

    click(&mut visual, leak(previous_selector(1)));

    assert_eq!(shown_texts(&view, &visual), ["Hello", "first answer"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("1/2".to_owned())]
    );
    click(&mut visual, leak(next_selector(1)));
    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);
}

#[gpui::test]
async fn editing_a_user_message_branches_and_answers_it_and_the_old_branch_stays_reachable(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");

    open_editor_and_append(&mut visual, 0, " a story");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Tell me a story", "beta"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("2/2".to_owned()), None]
    );
    assert_eq!(stored_messages(&id).len(), 4);
    let prompts = completion_prompts(&runtime, &server);
    assert!(prompts[1].contains("Tell me a story"), "{}", prompts[1]);
    assert!(!prompts[1].contains("alpha"), "{}", prompts[1]);

    click(&mut visual, leak(previous_selector(0)));

    assert_eq!(shown_texts(&view, &visual), ["Tell me", "alpha"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("1/2".to_owned()), None]
    );
}

#[gpui::test]
async fn send_commits_a_user_messages_edit_and_escape_cancels_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");

    open_editor_and_append(&mut visual, 0, " nothing");
    assert_eq!(composer_text(&view, &visual), "Tell me nothing");
    visual.simulate_keystrokes("escape");

    assert!(!editing_in_composer(&view, &visual));
    assert_eq!(rendered(&mut visual, COMPOSER_EDIT_SELECTOR), None);
    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(stored_messages(&id).len(), 2, "cancelling stores nothing");
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);

    open_editor_and_append(&mut visual, 0, " a story");
    assert!(editing_in_composer(&view, &visual));
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    click(&mut visual, SEND_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Tell me a story", "beta"]);
    assert!(!editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn sending_an_unchanged_edit_of_the_last_message_resends_it_as_a_new_version(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");

    click(&mut visual, leak(edit_selector(0)));
    click(&mut visual, SEND_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Tell me", "beta"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("2/2".to_owned()), None]
    );
    assert_eq!(stored_messages(&id).len(), 4);
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[1], prompts[0], "the same message is asked again");
}

#[gpui::test]
async fn editing_an_assistant_message_branches_without_sending_a_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");

    open_editor_and_append(&mut visual, 1, " and more");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();

    assert_eq!(shown_texts(&view, &visual), ["Hello", "alpha and more"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3);
    assert_eq!(
        completion_prompts(&runtime, &server).len(),
        1,
        "only the original message was ever sent to the model"
    );
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(shown_texts(&view, &visual), ["Hello", "alpha"]);
}

#[gpui::test]
async fn after_switching_to_branch_1_of_2_the_next_message_sends_exactly_that_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta", "gamma"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(branch_labels(&view, &visual)[1], Some("1/2".to_owned()));

    send_message(&view, &mut visual, "Next question");

    let prompts = completion_prompts(&runtime, &server);
    let last = &prompts[2];
    let positions: Vec<usize> = ["Opening question", "alpha", "Next question"]
        .iter()
        .map(|text| {
            last.find(text)
                .unwrap_or_else(|| panic!("{text} missing: {last}"))
        })
        .collect();
    assert!(positions.is_sorted(), "{last}");
    assert!(!last.contains("beta"), "{last}");
    assert_eq!(
        shown_texts(&view, &visual),
        ["Opening question", "alpha", "Next question", "gamma"]
    );
}

#[gpui::test]
async fn a_branch_switch_waits_for_the_write_lock_without_blocking_the_window(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    let (release, holder) = hold_write_lock();

    // `click` would wait for the write, so the click is dispatched without it.
    let previous = bounds_of(&mut visual, leak(previous_selector(1)));
    visual.simulate_click(previous.center(), Modifiers::none());

    assert!(view.read_with(&visual, |view, _| view.work_busy()));
    assert_eq!(branch_labels(&view, &visual)[1], Some("2/2".to_owned()));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        branch_labels(&view, visual)[1] == Some("1/2".to_owned())
    });
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn nothing_is_sent_until_a_branch_switch_is_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta", "gamma"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    // `click` would wait for the write, so the click is dispatched without it.
    let previous = bounds_of(&mut visual, leak(previous_selector(1)));
    visual.simulate_click(previous.center(), Modifiers::none());

    // `type_message` clicks, which would wait for the write too.
    let composer = chat_value(&view, &visual, |chat, cx| chat.composer_focus(cx));
    visual.update(|window, cx| window.focus(&composer, cx));
    type_text(&mut visual, "Next question");
    press_enter(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.work_busy()));
    assert!(chat_value(&view, &visual, |chat, cx| {
        chat.send_unavailable_reason(cx).is_some()
    }));
    assert_eq!(composer_text(&view, &visual), "Next question");
    assert_eq!(shown_texts(&view, &visual), ["Opening question", "beta"]);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        branch_labels(&view, visual)[1] == Some("1/2".to_owned())
    });
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Opening question", "alpha", "Next question", "gamma"]
    );
    assert_eq!(completion_prompts(&runtime, &server).len(), 3);
    assert_eq!(stored_messages(&id).len(), 5);
}

#[gpui::test]
async fn a_branch_switch_that_cannot_be_stored_says_why_in_the_chat(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    {
        let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database opens");
        sessions_store::delete_session(&db, &id).expect("session is deleted");
    }

    click(&mut visual, leak(previous_selector(1)));

    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    let error = chat_error(&view, &visual).expect("the chat says why");
    assert!(error.contains(&id), "{error}");
    assert_eq!(branch_labels(&view, &visual)[1], Some("2/2".to_owned()));
}

#[gpui::test]
async fn copying_a_message_puts_its_stored_text_on_the_clipboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let text = "  exact text\n\twith   spacing \n";
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, text)],
    );

    click(&mut visual, leak(copy_selector(1)));

    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(text));
    click(&mut visual, leak(copy_selector(0)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Question"));
}

#[gpui::test]
async fn an_edit_made_while_a_reply_streams_is_sent_once_the_reply_is_stopped(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_draft(&view, &mut visual, "Half of an answer");

    open_editor_and_append(&mut visual, 0, " again");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(
        editing_in_composer(&view, &visual),
        "an edit waits for the reply as a send does"
    );
    assert_eq!(stored_messages(&id).len(), 2);
    click(&mut visual, STOP_SELECTOR);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 3);
    wait_for_idle_chat(&view, &mut visual);
    press_enter(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 4);

    let stored = stored_messages(&id);
    assert_eq!(
        stored[..3],
        [
            (Role::User, "Question".to_owned()),
            (Role::Assistant, "Old answer".to_owned()),
            (Role::Assistant, "Half of an answer".to_owned()),
        ],
        "the partial reply is kept as a sibling of the old one"
    );
    assert_eq!(stored[3], (Role::User, "Question again".to_owned()));
    wait_until(&mut visual, |_| stream.client_left());
    wait_until(&mut visual, |_| stream.following_prompt().is_some());
    let prompt = stream.following_prompt().expect("the edit is asked for");
    assert!(prompt.contains("Question again"), "{prompt}");
    for replaced in ["Old answer", "Half of an answer"] {
        assert!(!prompt.contains(replaced), "{replaced}: {prompt}");
    }
}

#[gpui::test]
async fn retrying_an_earlier_reply_while_another_streams_stops_it_and_asks_for_the_earlier_one(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
    click(&mut visual, leak(retry_row_selector(3)));
    wait_for_draft(&view, &mut visual, "Half of an answer");

    click(&mut visual, leak(retry_row_selector(1)));

    wait_until(&mut visual, |_| stream.following_prompt().is_some());
    let prompt = stream.following_prompt().expect("the retry is asked for");
    assert!(prompt.contains("Question"), "{prompt}");
    for later in ["Answer", "More", "Even more", "Half of an answer"] {
        assert!(!prompt.contains(later), "{later}: {prompt}");
    }
    assert!(stream.client_left(), "the first request was dropped");
    assert!(is_generating(&view, &visual));
    assert_eq!(
        stored_messages(&id).last(),
        Some(&(Role::Assistant, "Half of an answer".to_owned())),
        "the stopped reply is kept"
    );
}

#[gpui::test]
async fn a_failed_retry_of_a_reply_offers_retry_that_asks_for_a_sibling_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("warming up"))
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_replies(&runtime, &server, &["new answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &format!("{}/v1", server.uri()),
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );

    click(&mut visual, leak(retry_row_selector(1)));
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    // The old reply is shown again once the session is read back after the failure.
    settle_stored_work(&mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Question", "Old answer"],
        "the old reply is still shown after the failure"
    );
    assert_eq!(stored_messages(&id).len(), 2);
    assert!(chat_value(&view, &visual, |chat, _| chat.can_retry()));

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Question", "new answer"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(stored_messages(&id).len(), 3);
}

#[gpui::test]
async fn a_refused_edit_goes_back_to_the_composer_with_its_typed_text(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");
    open_editor_and_append(&mut visual, 0, " a story");
    // Another process turns the message into one that cannot be edited, so the edit is refused.
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
        .execute_batch("UPDATE messages SET role = 'summary' WHERE id = 0")
        .expect("the role is changed");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert!(editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "Tell me a story");
    assert_eq!(stored_messages(&id).len(), 2, "nothing was stored");
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);
}

/// Holds the write lock while another writer stores a message under `taken` in session `id`, at
/// the end of its current branch, so the next message stored under that id is refused once the
/// lock is released.
fn take_message_id(
    id: &str,
    taken: usize,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    hold_write_lock_then(format!(
        "INSERT INTO messages (id, session_id, parent_id, role, content, timestamp) \
         SELECT {taken}, session_id, id, 'system', 'Stored elsewhere', timestamp FROM messages \
         WHERE session_id = '{id}' AND id = {taken} - 1"
    ))
}

/// Sends an edit of the message in row 2 that is refused, and opens the message in row 0 in the
/// composer while it waits.
fn refuse_an_edit_while_another_is_open(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    id: &str,
    taken: usize,
) {
    open_editor_and_append(visual, 2, " too");
    let (release, holder) = take_message_id(id, taken);
    press_enter(visual);
    click(visual, leak(edit_selector(0)));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(visual, |visual| chat_error(view, visual).is_some());
    settle_stored_work(visual);
    assert!(editing_in_composer(view, visual));
    assert_eq!(composer_text(view, visual), "Tell me");
}

#[gpui::test]
async fn an_edit_refused_while_another_is_in_the_composer_opens_once_that_one_is_cancelled(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");
    send_message(&view, &mut visual, "And then");
    refuse_an_edit_while_another_is_open(&view, &mut visual, &id, 4);

    keys(&mut visual, "escape");

    assert!(editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "And then too");
}

#[gpui::test]
async fn an_edit_refused_while_another_is_in_the_composer_is_dropped_when_that_one_is_sent(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta", "gamma"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");
    send_message(&view, &mut visual, "And then");
    refuse_an_edit_while_another_is_open(&view, &mut visual, &id, 4);

    visual.simulate_input(" a story");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    assert!(!editing_in_composer(&view, &visual));
    // Back on the version the refused edit was made on, its message is shown again.
    click(&mut visual, leak(previous_selector(0)));
    wait_until(&mut visual, |visual| {
        shown_texts(&view, visual).get(2).map(String::as_str) == Some("And then")
    });
    click(&mut visual, leak(edit_selector(0)));
    keys(&mut visual, "escape");

    assert!(
        !editing_in_composer(&view, &visual),
        "the refused edit went with the send"
    );
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn opening_the_library_drops_an_edit_refused_while_another_is_in_the_composer(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");
    send_message(&view, &mut visual, "And then");
    refuse_an_edit_while_another_is_open(&view, &mut visual, &id, 4);

    click(&mut visual, LIBRARY_BUTTON_SELECTOR);

    assert!(!editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn a_message_refused_while_an_edit_is_in_the_composer_goes_back_to_the_draft_it_set_aside(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Tell me");
    let (release, holder) = take_message_id(&id, 2);
    type_message(&mut visual, "Next question");
    press_enter(&mut visual);
    click(&mut visual, leak(edit_selector(0)));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    assert_eq!(composer_text(&view, &visual), "Tell me");

    keys(&mut visual, "escape");

    assert!(!editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "Next question");
}

#[gpui::test]
async fn copy_takes_the_text_as_shown_while_edit_starts_from_the_stored_text(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(
        &[(Role::Assistant, "Good day, {{user}}. Shall we compute?")],
        Some(ADA_NAME),
        Some("Charles"),
    );
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Good day, Charles. Shall we compute?"]
    );

    click(&mut visual, leak(copy_selector(0)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some("Good day, Charles. Shall we compute?")
    );

    click(&mut visual, leak(edit_selector(0)));
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.editor_text(cx)),
        Some("Good day, {{user}}. Shall we compute?".to_owned()),
        "the editor holds what is stored, macros included"
    );
    visual.simulate_keystrokes("escape");

    send_message(&view, &mut visual, "Splendid");
    click(&mut visual, leak(retry_row_selector(2)));
    wait_for_idle_chat(&view, &mut visual);
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1].contains("Good day, Charles. Shall we compute?"),
        "{}",
        prompts[1]
    );
    assert!(!prompts[1].contains("{{user}}"), "{}", prompts[1]);
}

#[gpui::test]
async fn a_display_rule_changes_the_shown_text_but_not_the_stored_text_or_the_next_prompt(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_showing_with_rules(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Hi"), (Role::Assistant, "The colour is red")],
        &[display_rule("colour", "color", RuleTarget::Assistant)],
    );

    assert_eq!(shown_texts(&view, &visual), ["Hi", "The color is red"]);
    send_message(&view, &mut visual, "Again");

    assert_eq!(
        stored_messages(&id)[1],
        (Role::Assistant, "The colour is red".to_owned())
    );
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("The colour is red"), "{}", prompts[0]);
    assert!(!prompts[0].contains("The color is red"), "{}", prompts[0]);
}

#[gpui::test]
async fn during_an_edit_no_command_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    click(&mut visual, leak(edit_selector(0)));
    select_all_and_clear(&mut visual);

    submit(&mut visual, "/retry");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Commands are unavailable while editing a message.")
    );
    assert_eq!(composer_text(&view, &visual), "/retry", "the text is kept");
    assert!(editing_in_composer(&view, &visual));
    assert_eq!(stored_messages(&id).len(), 2);
}

#[gpui::test]
async fn switching_sessions_or_opening_the_library_cancels_an_edit_and_brings_back_the_draft(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("First", 1), ("Second", 1)]);
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    click_row(&mut visual, &ids[0]);
    type_message(&mut visual, "my draft");
    click(&mut visual, leak(edit_selector(0)));
    assert_eq!(composer_text(&view, &visual), "message 0");

    click_row(&mut visual, &ids[1]);

    assert!(!editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "my draft");

    click(&mut visual, leak(edit_selector(0)));
    assert!(editing_in_composer(&view, &visual));
    click(&mut visual, LIBRARY_BUTTON_SELECTOR);

    assert!(!editing_in_composer(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "my draft");
}
