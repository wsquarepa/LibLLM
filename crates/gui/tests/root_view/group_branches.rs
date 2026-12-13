//! Branch operations in a group: retry, `/continue` and editing a user message keep each reply's
//! speaker and the turn balance.

use adamantine_core::config::Config;
use adamantine_core::group_chat::base_action_value;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{edit_selector, previous_selector, retry_row_selector};
use adamantine_gui::composer_chips::{PROMPT_CHIP_SELECTOR, PROMPT_NOTE_SELECTOR};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;
use wiremock::MockServer;

use crate::support::*;

/// A mocked server answering with `replies` in turn, and the app opened on a stored group of Ada
/// Lovelace then Bob Builder in Action value mode, where Ada speaks before Bob, whose branch is
/// `messages`.
fn open_group(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    replies: &[&str],
    messages: &[(Role, Option<&str>, &str)],
) -> (MockServer, Entity<AppView>, VisualTestContext, String) {
    let server = start_mock_backend(runtime);
    mount_replies(runtime, &server, replies);
    cx.executor().allow_parking();
    let (view, visual, id) = open_group_with(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        GroupSetup::default(),
        messages,
        None,
    );
    (server, view, visual, id)
}

/// The name in the header of row `index`.
fn author(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> String {
    chat_value(view, visual, |chat, cx| {
        chat.message_header(index, cx)
            .unwrap_or_else(|| panic!("row {index} has a header"))
            .name
    })
}

#[gpui::test]
async fn retrying_a_group_reply_asks_its_speaker_again_and_restores_the_action_values(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (_server, view, mut visual, id) =
        open_group(cx, &runtime, &["Ada here", "Bob here", "Bob again"], &[]);
    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello both", "Ada here", "Bob here"]
    );

    click(&mut visual, leak(retry_row_selector(2)));
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello both", "Ada here", "Bob again"]
    );
    assert_eq!(author(&view, &visual, 2), BOB);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, None, Some("2/2".to_owned())]
    );
    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
    // As they were before Bob's turn: Ada had taken hers, Bob had not.
    assert_eq!(stored_action_values(&id), [base_action_value(1.0), 0.5]);
    assert_eq!(chat_error(&view, &visual), None);

    click(&mut visual, leak(previous_selector(2)));

    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello both", "Ada here", "Bob here"]
    );
    assert_eq!(author(&view, &visual, 2), BOB);
}

#[gpui::test]
async fn slash_continue_extends_a_group_reply_as_its_speaker_in_a_new_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (server, view, mut visual, id) = open_group(
        cx,
        &runtime,
        &[" and whole."],
        &[
            (Role::User, None, "Hello both"),
            (Role::Assistant, Some(BOB), "Half"),
        ],
    );

    submit(&mut visual, "/continue");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello both", "Half and whole."]
    );
    assert_eq!(author(&view, &visual, 1), BOB);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_speakers(&id), [Some(BOB.to_owned())]);
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].trim_end().ends_with("Bob Builder: Half"),
        "{}",
        prompts[0]
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn an_edited_user_message_in_a_group_is_answered_by_the_turn_chain(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (_server, view, mut visual, id) = open_group(
        cx,
        &runtime,
        &["Ada again", "Bob too"],
        &[
            (Role::User, None, "Hello"),
            (Role::Assistant, Some(ADA), "Hi"),
        ],
    );

    click(&mut visual, leak(edit_selector(0)));
    visual.simulate_input(" again");
    visual.run_until_parked();
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello again", "Ada again", "Bob too"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("2/2".to_owned()), None, None]
    );
    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn a_group_retry_heads_its_reply_row_with_the_speaker_as_soon_as_it_starts(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Bob again"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[
            (Role::User, None, "Hello both"),
            (Role::Assistant, Some(ADA), "Ada here"),
            (Role::Assistant, Some(BOB), "Bob here"),
        ],
        None,
    );

    // The turn waits for the note to be stored, so the header is read before the chain announces
    // Bob.
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_NOTE_SELECTOR);
    visual.simulate_input("It rains");
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, "escape");
    click_unsettled(&mut visual, leak(retry_row_selector(2)));

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.draft().map(str::to_owned)),
        Some(String::new()),
        "row 2 is the reply being asked for"
    );
    assert_eq!(author(&view, &visual, 2), BOB);

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        replies.release();
        !is_generating(&view, visual)
    });
    assert_eq!(author(&view, &visual, 2), BOB);
}

#[gpui::test]
async fn retrying_a_group_reply_with_no_recorded_speaker_names_the_writer_as_its_header_does(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Again"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[
            (Role::User, None, "Hello both"),
            (Role::Assistant, None, "Unsigned"),
        ],
        None,
    );

    let retry = rendered(&mut visual, leak(retry_row_selector(1))).expect("Retry is rendered");
    visual.simulate_click(retry.center(), Modifiers::none());

    assert_eq!(author(&view, &visual, 1), ADA);
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.writing_status(cx)),
        Some(format!("{ADA} is writing\u{2026} 0s"))
    );

    wait_until(&mut visual, |visual| {
        replies.release();
        !is_generating(&view, visual)
    });
}
