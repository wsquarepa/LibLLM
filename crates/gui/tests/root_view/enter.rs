//! What Enter does now.

use adamantine_core::config::Config;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::Role;
use gpui::TestAppContext;
use tokio::runtime::Runtime;

use crate::support::*;

#[gpui::test]
async fn retry_during_a_reply_asks_for_that_reply_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["O"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Say hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "O");

    type_message(&mut visual, "/retry");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        stream.following_prompt().is_some() || chat_error(&view, visual).is_some()
    });

    assert_eq!(chat_error(&view, &visual), None);
    assert!(is_generating(&view, &visual));
    assert_eq!(shown_texts(&view, &visual), ["Say hello"]);
    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Say hello".to_owned()),
            (Role::Assistant, "O".to_owned())
        ]
    );
}

#[gpui::test]
async fn retry_before_a_members_first_word_asks_that_member_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![Vec::new()]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &stream.api_url,
        GroupSetup {
            mode: ChatMode::RoundRobin,
            ..GroupSetup::default()
        },
        &[
            (Role::User, None, "Hi"),
            (Role::Assistant, Some(ADA), "Welcome."),
        ],
        None,
    );
    submit(&mut visual, "/next");
    wait_until(&mut visual, |visual| {
        let status = chat_value(&view, visual, |chat, cx| chat.writing_status(cx));
        status.is_some_and(|status| status.starts_with(BOB))
    });

    submit(&mut visual, "/retry");
    wait_until(&mut visual, |visual| {
        stream.following_prompt().is_some() || chat_error(&view, visual).is_some()
    });

    let prompt = stream.following_prompt().expect("a reply is asked for");
    assert!(prompt.contains("Welcome."), "{prompt}");
    assert!(prompt.trim_end().ends_with("Bob Builder:"), "{prompt}");
    assert_eq!(stored_messages(&id).len(), 2);
}
