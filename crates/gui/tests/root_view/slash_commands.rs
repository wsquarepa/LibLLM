//! Slash commands typed into the composer, their suggestions and the composer's keys with Send
//! with Enter off.

use std::collections::BTreeSet;

use adamantine_core::commands::COMMANDS;
use adamantine_core::config::Config;
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::session::Role;
use adamantine_gui::chat_view::{
    COMMAND_DRAWER_SELECTOR, COMMAND_NOTE_SELECTOR, drawer_row_selector, edit_selector,
};
use adamantine_gui::sidebar::row_selector;
use gpui::{InputEvent as _, KeyDownEvent, Keystroke, Modifiers, TestAppContext};
use tokio::runtime::Runtime;

use crate::support::*;

#[gpui::test]
async fn slash_clear_opens_a_new_blank_chat_and_clears_the_composer(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/clear");

    let stored = stored_sessions();
    assert_eq!(stored.len(), 2);
    let created = stored.iter().find(|s| s.id != id).expect("a new session");
    assert_eq!(open_id(&view, &visual), Some(created.id.clone()));
    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(chat_note(&view, &visual), None);
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn slash_retry_adds_a_reply_branch(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["first answer", "second answer"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    send_message(&view, &mut visual, "Hello");

    submit(&mut visual, "/retry");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello", "second answer"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3, "the first reply is kept");
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_retry_without_a_reply_says_so(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/retry");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no reply to retry.")
    );
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn macro_commands_send_and_store_the_expansion(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(&runtime, &server, &["ok", "ok"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured_with_rules(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        &[],
        &[RegexRule {
            scopes: BTreeSet::from([Scope::Display, Scope::PromptSend]),
            ..display_rule("colour", "color", RuleTarget::User)
        }],
    );
    wait_for_strip(&view, &mut visual, |strip| {
        strip == format!("{BASE_TOKENS} / 8,192 tokens")
    });
    store_macro("Greet", "colour {{char}} [{{}}] @draft.txt");
    let (_files, paths) = files_on_disk(&[("notes.md", "MACRO ATTACHMENT TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });

    for (invocation, stored_expansion, shown_expansion) in [
        (
            "/macro gReEt  two  words ",
            "colour {{char}} [ two  words ] @draft.txt",
            "color {{char}} [ two  words ] @draft.txt",
        ),
        (
            "/m GREET\ta second time",
            "colour {{char}} [a second time] @draft.txt",
            "color {{char}} [a second time] @draft.txt",
        ),
    ] {
        submit(&mut visual, invocation);
        assert_eq!(chat_note(&view, &visual), None, "{invocation}");
        wait_for_idle_chat(&view, &mut visual);
        let prompts = completion_prompts(&runtime, &server);
        let prompt = prompts.last().expect("the macro starts a reply");
        assert!(prompt.contains(shown_expansion), "{prompt}");
        assert!(!prompt.contains(invocation), "{prompt}");
        assert_eq!(
            shown_texts(&view, &visual).last().map(String::as_str),
            Some("ok")
        );
        assert!(shown_texts(&view, &visual).contains(&shown_expansion.to_owned()));
        assert!(stored_messages(&id).contains(&(Role::User, stored_expansion.to_owned())));
        assert_eq!(composer_text(&view, &visual), "");
    }

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[0].contains("MACRO ATTACHMENT TEXT"),
        "{}",
        prompts[0]
    );
    assert_eq!(
        stored_messages(&id)
            .iter()
            .filter(|(role, _)| *role == Role::User)
            .count(),
        2
    );
}

#[gpui::test]
async fn an_unknown_or_invalid_macro_keeps_the_draft_and_sends_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);

    store_macro("broken", "Hello {{typo}}");
    store_macro("empty", "{{1}}");

    for (invocation, note) in [
        ("/macro absent  hello", "Unknown macro \"absent\"."),
        (
            "/m broken hello",
            "{{typo}} is not a valid macro placeholder.",
        ),
        (
            "/macro empty",
            "Macro \"empty\" expanded to an empty message.",
        ),
    ] {
        select_all_and_clear(&mut visual);
        submit(&mut visual, invocation);

        assert_eq!(chat_note(&view, &visual).as_deref(), Some(note));
        assert!(rendered(&mut visual, COMMAND_NOTE_SELECTOR).is_some());
        assert_eq!(composer_text(&view, &visual), invocation);
        assert!(stored_messages(&id).is_empty());
        assert!(completion_prompts(&runtime, &server).is_empty());
    }
}

#[gpui::test]
async fn changing_the_draft_drops_a_pending_macro_result(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    store_macro("greet", "Hello {{1}}!");

    for invocation in ["/macro greet Ada", "/macro missing"] {
        select_all_and_clear(&mut visual);
        paste_into_composer(&mut visual, invocation);
        // Dispatch both inputs without pumping the foreground executor between them.
        visual.update(|window, cx| {
            let enter = KeyDownEvent {
                keystroke: Keystroke {
                    modifiers: Modifiers::none(),
                    key: "enter".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            };
            window.dispatch_event(enter.to_platform_input(), cx);
        });
        visual.update(|window, cx| {
            window.dispatch_keystroke(Keystroke::parse("x").expect("x parses"), cx);
        });
        settle_stored_work(&mut visual);
        wait_for_idle_chat(&view, &mut visual);

        assert_eq!(composer_text(&view, &visual), format!("{invocation}x"));
        assert_eq!(chat_note(&view, &visual), None);
        assert!(stored_messages(&id).is_empty());
        assert!(completion_prompts(&runtime, &server).is_empty());
    }
}

#[gpui::test]
async fn a_macro_looked_up_in_one_session_is_not_run_in_another(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("First", 0), ("Second", 0)]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    store_macro("greet", "Hello {{1}}!");
    click_row(&mut visual, &ids[0]);
    let hold = view.update(&mut visual, |view, _| view.hold_macro_lookups());
    let invocation = "/macro greet Ada";

    paste_into_composer(&mut visual, invocation);
    press_enter(&mut visual);
    // A click that settled the view would wait for the held lookup.
    let second_row = rendered(&mut visual, leak(row_selector(&ids[1]))).expect("the row is shown");
    visual.simulate_click(second_row.center(), Modifiers::none());
    wait_until(&mut visual, |visual| {
        open_id(&view, visual).as_deref() == Some(ids[1].as_str())
    });
    drop(hold);
    settle_stored_work(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    for id in &ids {
        assert_eq!(stored_messages(id), Vec::new());
    }
    assert!(completion_prompts(&runtime, &server).is_empty());
    assert_eq!(composer_text(&view, &visual), invocation);
}

#[gpui::test]
async fn editing_a_user_message_does_not_run_a_macro(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) =
        open_chat(cx, &mock_backend_url(&server), &[(Role::User, "Original")]);
    store_macro("greet", "Hello {{1}}!");
    click(&mut visual, leak(edit_selector(0)));
    select_all_and_clear(&mut visual);
    submit(&mut visual, "/macro greet Ada");

    assert_eq!(composer_text(&view, &visual), "/macro greet Ada");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Commands are unavailable while editing a message.")
    );
    assert_eq!(stored_messages(&id), [(Role::User, "Original".to_owned())]);
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn continue_without_an_assistant_reply_explains_why(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &format!("{}/v1", server.uri()),
        &[(Role::User, "Hello")],
    );

    submit(&mut visual, "/continue");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no assistant reply to continue.")
    );
    assert!(rendered(&mut visual, COMMAND_NOTE_SELECTOR).is_some());
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn an_unknown_command_is_refused_and_its_text_kept(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "/frobnicate now");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown command /frobnicate")
    );
    assert_eq!(composer_text(&view, &visual), "/frobnicate now");
    assert_eq!(stored_messages(&id), Vec::new());
    assert!(completion_prompts(&runtime, &server).is_empty());

    visual.simulate_input("!");
    visual.run_until_parked();
    assert_eq!(chat_note(&view, &visual), None, "typing dismisses the note");
}

#[gpui::test]
async fn a_double_slash_sends_a_message_that_starts_with_a_slash(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "//new");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_messages(&id)[0], (Role::User, "/new".to_owned()));
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);
    assert_eq!(stored_sessions().len(), 1, "no new chat was opened");
}

#[gpui::test]
async fn typing_a_slash_lists_every_command_and_each_letter_narrows_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    paste_into_composer(&mut visual, "/c");
    visual.simulate_keystrokes("backspace");
    visual.run_until_parked();
    assert_eq!(composer_text(&view, &visual), "/");
    let all: Vec<&str> = COMMANDS.iter().map(|command| command.name).collect();
    let mut listed = drawer_commands(&view, &visual);
    listed.sort_unstable();
    let mut expected = all.clone();
    expected.sort_unstable();
    assert_eq!(listed, expected);
    assert!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR).is_some());
    assert!(rendered(&mut visual, leak(drawer_row_selector("/retry"))).is_some());

    visual.simulate_input("cl");
    visual.run_until_parked();
    assert_eq!(drawer_commands(&view, &visual), ["/clear"]);
    assert!(drawer_commands(&view, &visual).len() < all.len());

    visual.simulate_input("x");
    visual.run_until_parked();
    assert!(drawer_commands(&view, &visual).is_empty());
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);
}

#[gpui::test]
async fn with_send_with_enter_off_enter_adds_a_line_and_shift_enter_sends(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_sending_with_shift_enter(cx, &server);
    type_message(&mut visual, "first line");

    press_enter(&mut visual);
    visual.run_until_parked();
    type_text(&mut visual, "second line");
    assert_eq!(composer_text(&view, &visual), "first line\nsecond line");
    assert_eq!(stored_messages(&id), Vec::new(), "Enter does not send");

    press_shift_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "first line\nsecond line".to_owned()),
        "Shift+Enter sends without adding a line of its own"
    );
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn with_send_with_enter_off_the_primary_modifier_and_enter_still_send(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_sending_with_shift_enter(cx, &server);
    type_message(&mut visual, "hi");

    keys(&mut visual, primary_enter());
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(stored_messages(&id)[0], (Role::User, "hi".to_owned()));
}

#[gpui::test]
async fn with_send_with_enter_off_shift_enter_completes_a_command_and_then_runs_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat_sending_with_shift_enter(cx, &server);
    paste_into_composer(&mut visual, "/cle");

    press_shift_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(composer_text(&view, &visual), "/clear");
    assert_eq!(stored_sessions().len(), 1);

    press_shift_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(stored_sessions().len(), 2);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn up_down_and_tab_choose_and_complete_a_suggestion(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    paste_into_composer(&mut visual, "/c");
    assert_eq!(highlighted_command(&view, &visual), Some("/continue"));

    visual.simulate_keystrokes("down");
    assert_eq!(highlighted_command(&view, &visual), Some("/clear"));
    visual.simulate_keystrokes("up");
    assert_eq!(highlighted_command(&view, &visual), Some("/continue"));
    visual.simulate_keystrokes("down");
    visual.simulate_keystrokes("tab");

    assert_eq!(composer_text(&view, &visual), "/clear");
    assert_eq!(highlighted_command(&view, &visual), Some("/clear"));
}

#[gpui::test]
async fn enter_completes_a_partial_name_and_runs_a_complete_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    paste_into_composer(&mut visual, "/cle");

    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(
        composer_text(&view, &visual),
        "/clear",
        "Enter only completes"
    );
    assert_eq!(stored_sessions().len(), 1);

    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(
        stored_sessions().len(),
        2,
        "Enter on a complete name runs it"
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(drawer_commands(&view, &visual).is_empty());
}

#[gpui::test]
async fn escape_closes_the_suggestions_and_enter_then_submits_the_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    paste_into_composer(&mut visual, "/cl");

    visual.simulate_keystrokes("escape");
    assert!(drawer_commands(&view, &visual).is_empty());
    assert_eq!(composer_text(&view, &visual), "/cl");

    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown command /cl")
    );
}
