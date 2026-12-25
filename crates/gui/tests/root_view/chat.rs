//! Streaming chat: sending, stopping, continuing, failures, following new text, and the context
//! strip with the server probes that feed it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adamantine_app::sessions_store;
use adamantine_app::settings::SettingChange;
use adamantine_core::character::CharacterCard;
use adamantine_core::config::{AuthKind, Config, SummarizationConfig};
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::Role;
use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};
use adamantine_gui::app_view::{AppView, ModelStatus, OPEN_COMMAND_DRAWER_KEYS};
use adamantine_gui::chat_view::{
    CHAT_ERROR_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR, CONTEXT_STRIP_SELECTOR,
    DRAFT_SELECTOR, MESSAGE_LIST_SELECTOR, RETRY_SELECTOR, SEND_SELECTOR, STOP_SELECTOR,
    UNAVAILABLE_SELECTOR, message_selector, previous_selector, raw_toggle_selector,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::screens::UNLOCK_SELECTOR;
use adamantine_gui::settings_modal::{CLOSE_SELECTOR, Field, SEND_WITH_ENTER_SELECTOR, Section};
use adamantine_gui::sidebar::row_selector;
use adamantine_storage::db::Database;
use gpui::{
    Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::message_edits::two_chats;
use crate::reply_failures::refuse_replies;
use crate::support::*;

#[gpui::test]
async fn the_chat_shows_each_message_of_the_branch_with_its_role(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Is anyone there?"),
            (Role::Assistant, "Yes, I am here."),
        ],
    );

    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Is anyone there?".to_owned()),
            (Role::Assistant, "Yes, I am here.".to_owned())
        ]
    );
    let first = rendered(&mut visual, leak(message_selector(0))).expect("first message renders");
    let second = rendered(&mut visual, leak(message_selector(1))).expect("second message renders");
    assert!(first.origin.y < second.origin.y);
    assert!(rendered(&mut visual, COMPOSER_SELECTOR).is_some());
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, STOP_SELECTOR), None);
}

#[gpui::test]
async fn a_streamed_reply_appears_as_it_arrives_and_is_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["Hello"]), phase(&[" wor"]), phase(&["ld"])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Say hello");
    press_enter(&mut visual);
    visual.run_until_parked();

    assert!(is_generating(&view, &visual));
    assert_eq!(
        composer_text(&view, &visual),
        "",
        "sending clears the composer"
    );
    assert!(rendered(&mut visual, STOP_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, SEND_SELECTOR), None);
    wait_for_draft(&view, &mut visual, "Hello");
    assert!(rendered(&mut visual, DRAFT_SELECTOR).is_some());
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Say hello".to_owned())],
        "the sent message is stored before the reply arrives"
    );
    stream.release();
    wait_for_draft(&view, &mut visual, "Hello wor");
    stream.release();
    wait_for_draft(&view, &mut visual, "Hello world");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);

    let expected = [
        (Role::User, "Say hello".to_owned()),
        (Role::Assistant, "Hello world".to_owned()),
    ];
    assert_eq!(stored_messages(&id), expected);
    assert_eq!(shown_messages(&view, &visual), expected);
    assert_eq!(draft(&view, &visual), None);
    assert_eq!(chat_error(&view, &visual), None);
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, STOP_SELECTOR), None);
}

#[gpui::test]
async fn stopping_mid_stream_keeps_the_partial_reply_as_a_branch(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once upon", " a time"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once upon a time");

    tab_past_the_chips(&view, &mut visual);
    activate_focused(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    let expected = [
        (Role::User, "Tell a story".to_owned()),
        (Role::Assistant, "Once upon a time".to_owned()),
    ];
    assert_eq!(stored_messages(&id), expected);
    assert_eq!(shown_messages(&view, &visual), expected);
    assert_eq!(chat_error(&view, &visual), None);
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_typing_reaches_the_composer(&view, &mut visual);
    wait_until(&mut visual, |_| stream.client_left());
}

#[gpui::test]
async fn double_clicking_send_does_not_stop_the_reply_it_started(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Hello"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Say hello");

    double_click(&mut visual, SEND_SELECTOR);
    wait_for_draft(&view, &mut visual, "Hello");

    assert!(is_generating(&view, &visual));
    assert!(rendered(&mut visual, STOP_SELECTOR).is_some());
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn continuing_a_reply_streams_its_extension_and_keeps_the_original_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[" a time"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Tell a story"), (Role::Assistant, "Once upon")],
    );

    submit(&mut visual, "/continue");
    wait_for_draft(&view, &mut visual, "Once upon a time");
    assert_eq!(stored_messages(&id).len(), 2);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "Once upon a time"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3);
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(shown_texts(&view, &visual), ["Tell a story", "Once upon"]);
}

#[gpui::test]
async fn escape_stops_generation(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Partial"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go on");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Partial");

    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Go on".to_owned()),
            (Role::Assistant, "Partial".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_server_error_is_shown_under_the_messages_with_url_and_status(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("model exploded"),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    type_message(&mut visual, "Will this work?");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("an error is shown");
    assert_eq!(error, "The server failed: model exploded.");
    click(&mut visual, CHAT_ERROR_DETAILS_SELECTOR);
    let url = format!("{}/v1/completions", server.uri());
    assert_report_text(&feedback, "What went wrong", &["HTTP status 500", &url]);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(rendered(&mut visual, CHAT_ERROR_SELECTOR).is_some());
    let message = rendered(&mut visual, leak(message_selector(0))).expect("the message stays");
    let error_bounds = rendered(&mut visual, CHAT_ERROR_SELECTOR).expect("the error renders");
    assert!(
        error_bounds.origin.y > message.origin.y,
        "the error sits under the last message"
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Will this work?".to_owned())],
        "the message stays and no reply is created"
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(!is_generating(&view, &visual));
}

#[gpui::test]
async fn a_failure_before_the_server_answers_names_the_url_and_offers_a_retry(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let unused = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("port is bound");
    let api_url = format!("http://{}/v1", unused.local_addr().expect("local address"));
    drop(unused);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &api_url, &[]);
    type_message(&mut visual, "Anyone home?");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("an error is shown");
    assert!(error.contains(&format!("{api_url}/completions")), "{error}");
    assert_eq!(
        composer_text(&view, &visual),
        "",
        "the message is on record, not in the composer"
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Anyone home?".to_owned())]
    );
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());
}

#[gpui::test]
async fn the_first_message_of_an_empty_store_starts_a_session_and_is_sent_once(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Anyone home?");
    assert_eq!(chat_shows(&view, &visual), None);
    assert_eq!(send_unavailable(&view, &visual), None);

    press_enter(&mut visual);
    press_enter(&mut visual);
    wait_until(&mut visual, |_| {
        stored_sessions()
            .first()
            .is_some_and(|session| stored_messages(&session.id).len() == 2)
    });
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_sessions().len(), 1, "a second Enter starts no other");
    assert_eq!(composer_text(&view, &visual), "");
    let shown = shown_messages(&view, &visual);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[0], (Role::User, "Anyone home?".to_owned()));
}

#[gpui::test]
async fn a_first_message_whose_session_cannot_be_created_stays_in_the_composer(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    save_chat_config(&server, Some(&PersonaId::generate()));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Anyone home?");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let error = chat_error(&view, &visual).expect("an error is shown");
    assert!(
        error.contains("Default persona in Settings › General"),
        "{error}"
    );
    assert!(rendered(&mut visual, CHAT_ERROR_SELECTOR).is_some());
    assert_eq!(composer_text(&view, &visual), "Anyone home?");
    assert!(stored_sessions().is_empty());
}

#[gpui::test]
async fn send_is_disabled_without_a_connection_and_gives_the_reason(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Chat", 0)]);
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Anyone home?");

    let reason = send_unavailable(&view, &visual).expect("Send is disabled");
    assert_eq!(
        Some(reason.as_str()),
        chat_value(&view, &visual, |chat, _| chat
            .unavailable()
            .map(str::to_owned))
        .as_deref()
    );
    assert!(reason.contains("config.toml"), "{reason}");
    tab_past_the_chips(&view, &mut visual);
    assert!(
        !action_focused(&view, &mut visual),
        "Send is not a Tab stop"
    );
}

#[gpui::test]
async fn a_chat_without_loaded_settings_says_why_it_cannot_send_and_keeps_the_text(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Chat", 0)]);
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Anyone home?");
    press_enter(&mut visual);
    click(&mut visual, SEND_SELECTOR);

    let note = chat_value(&view, &visual, |chat, _| {
        chat.unavailable().map(str::to_owned)
    })
    .expect("the chat says why it cannot send");
    assert!(note.contains("config.toml"), "{note}");
    assert!(note.contains("failed to parse"), "{note}");
    assert_eq!(sidebar_error(&view, &visual), None);
    open_settings(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(sidebar_error(&view, &visual), None);
    assert_eq!(
        send_unavailable(&view, &visual).as_deref(),
        Some(note.as_str())
    );
    let reason = bounds_of(&mut visual, UNAVAILABLE_SELECTOR);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    let gap = card.top() - reason.bottom();
    assert!(gap >= px(0.) && gap <= px(8.), "{reason:?} {card:?}");
    assert_eq!(composer_text(&view, &visual), "Anyone home?");
    assert_eq!(stored_messages(&ids[0]), Vec::new());
    assert!(
        runtime
            .block_on(server.received_requests())
            .expect("requests are recorded")
            .iter()
            .all(|request| request.url.path() != "/v1/completions"),
        "nothing was sent"
    );

    visual.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.change_setting(SettingChange::ShowThinking(true), window, cx);
        });
    });
    settle_stored_work(&mut visual);
    assert_eq!(
        send_unavailable(&view, &visual).as_deref(),
        Some(note.as_str())
    );

    std::fs::write(
        adamantine_config::config_path(),
        format!("api_url = {:?}\n", mock_backend_url(&server)),
    )
    .expect("the malformed config is repaired on disk");
    open_settings(&mut visual);
    settle_stored_work(&mut visual);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, CLOSE_SELECTOR);

    assert_eq!(rendered(&mut visual, UNAVAILABLE_SELECTOR), None);
    focus_composer(&mut visual);
    press_enter(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&ids[0]).len() == 2);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn a_bearer_token_set_in_settings_is_sent_with_the_next_chat_request(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(header(
                "authorization",
                format!("Bearer {BEARER_TOKEN}").as_str(),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&["Welcome"])))
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    type_message(&mut visual, "Let me in");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    assert!(chat_value(&view, &visual, |chat, _| chat.can_retry()));

    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    type_into(&mut visual, Field::BearerToken.selector(), BEARER_TOKEN);
    click(&mut visual, CLOSE_SELECTOR);
    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Let me in".to_owned()),
            (Role::Assistant, "Welcome".to_owned())
        ]
    );
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let authorizations: Vec<Option<String>> = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| {
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        authorizations,
        [None, Some(format!("Bearer {BEARER_TOKEN}"))],
        "the first request went out before the token existed, the next one carries it"
    );
}

#[gpui::test]
async fn an_empty_reply_shows_a_retry_and_keeps_only_the_user_message(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["", "Here now"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    submit(&mut visual, "Are you there?");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    settle_stored_work(&mut visual);
    assert_eq!(
        chat_error(&view, &visual).as_deref(),
        Some("The model returned an empty reply")
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Are you there?".to_owned())]
    );
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Are you there?", "Here now"]);
    assert!(chat_error(&view, &visual).is_none());
}

#[gpui::test]
async fn a_reply_the_receive_rules_remove_says_so_and_keeps_only_the_user_message(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["<junk>"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured_with_rules(
        cx,
        Config::default(),
        &format!("{}/v1", server.uri()),
        &[],
        &[RegexRule {
            scopes: BTreeSet::from([Scope::PromptRecv]),
            ..display_rule("<junk>", "", RuleTarget::Assistant)
        }],
    );

    submit(&mut visual, "Are you there?");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    assert_eq!(
        chat_error(&view, &visual).as_deref(),
        Some("Your regex rules removed the whole reply")
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Are you there?".to_owned())]
    );
}

#[gpui::test]
async fn retrying_a_failed_reply_answers_the_stored_message_without_sending_it_again(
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
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Ready", " now"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    type_message(&mut visual, "Are you up?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
    settle_stored_work(&mut visual);
    assert!(chat_value(&view, &visual, |chat, _| chat.can_retry()));

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    let expected = [
        (Role::User, "Are you up?".to_owned()),
        (Role::Assistant, "Ready now".to_owned()),
    ];
    assert_eq!(
        stored_messages(&id),
        expected,
        "one user message, one reply"
    );
    assert_eq!(shown_messages(&view, &visual), expected);
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, RETRY_SELECTOR), None);
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let completions = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .count();
    assert_eq!(completions, 2);
}

#[gpui::test]
async fn switching_sessions_mid_generation_keeps_the_partial_reply_in_the_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Other", 0), ("Busy", 0)]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
    type_message(&mut visual, "Please answer");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half of an answer");

    click_row(&mut visual, &ids[0]);
    wait_until(&mut visual, |_| stored_messages(&ids[1]).len() == 2);

    assert_eq!(
        stored_messages(&ids[1]),
        [
            (Role::User, "Please answer".to_owned()),
            (Role::Assistant, "Half of an answer".to_owned())
        ]
    );
    assert_eq!(
        stored_messages(&ids[0]),
        Vec::new(),
        "nothing lands in the new session"
    );
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(shown_messages(&view, &visual), Vec::new());
    assert!(!is_generating(&view, &visual));
    assert_eq!(draft(&view, &visual), None);
    wait_until(&mut visual, |_| stream.client_left());
    click_row(&mut visual, &ids[1]);
    assert_eq!(shown_messages(&view, &visual).len(), 2);
}

/// What the chat was doing when the user opened another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// Its message waits to be stored.
    Waiting,
    /// A reply streams in.
    Replying,
    /// The reply is stored, and the session not yet shown with it.
    Ended,
    /// The reply broke off, which the chat says.
    Failed,
    /// The reply could not be stored.
    Unsaved,
}

#[gpui::test]
async fn opening_another_session_leaves_nothing_of_the_former_whatever_it_was_doing(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for moment in [
        Moment::Waiting,
        Moment::Replying,
        Moment::Ended,
        Moment::Failed,
        Moment::Unsaved,
    ] {
        let phases = vec![phase(&["<think>plan</think>Half"])];
        let stream = if moment == Moment::Failed {
            ScriptedStream::failing(&runtime, phases)
        } else {
            ScriptedStream::start(&runtime, phases)
        };
        let _data_dir = isolated_data_dir();
        // Both hold messages of the same ids, so what is kept by id would show.
        let (startup, ids) = two_chats();
        let (view, mut visual) =
            open_chatting_configured(cx, reasoning_config(), &stream.api_url, startup);
        visual.simulate_resize(size(px(1200.), px(1600.)));
        click(&mut visual, leak(raw_toggle_selector(1)));
        type_message(&mut visual, "And then?");
        let held = (moment == Moment::Waiting).then(hold_write_lock);
        press_enter(&mut visual);
        if moment != Moment::Waiting {
            wait_for_draft(&view, &mut visual, "Half");
        }
        match moment {
            Moment::Waiting | Moment::Replying => {}
            Moment::Ended => {
                stream.release();
                // One task at a time, so that the click lands before the session is read again.
                let mut steps = 0;
                while is_generating(&view, &visual) {
                    if !visual.executor().tick() {
                        steps += 1;
                        assert!(steps < WAIT_STEPS, "the reply did not end");
                        std::thread::sleep(WAIT_STEP);
                    }
                }
                let stored = chat_value(&view, &visual, |chat, _| {
                    chat.messages()
                        .iter()
                        .all(|message| message.node_id.is_some())
                });
                assert!(!stored, "the session was shown again already");
            }
            Moment::Failed | Moment::Unsaved => {
                if moment == Moment::Unsaved {
                    refuse_replies();
                }
                stream.release();
                wait_for_idle_chat(&view, &mut visual);
                assert!(chat_error(&view, &visual).is_some());
            }
        }

        click_without_running_tasks(&mut visual, leak(row_selector(&ids[0])));
        if moment == Moment::Unsaved {
            click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        }
        wait_until(&mut visual, |visual| {
            open_id(&view, visual).as_ref() == Some(&ids[0])
        });
        if let Some((release, holder)) = held {
            release.send(()).expect("the lock holder is waiting");
            holder.join().expect("the lock holder ends");
        }
        settle_stored_work(&mut visual);

        assert_eq!(
            shown_texts(&view, &visual),
            FOUR_MESSAGES.map(|(_, text)| text),
            "{moment:?}"
        );
        chat_value(&view, &visual, |chat, cx| {
            let texts = [
                chat.draft(),
                chat.error(),
                chat.note(),
                chat.raw_text(1, cx).as_deref(),
                chat.reasoning_label(4).as_deref(),
                chat.writing_status(cx).as_deref(),
            ]
            .map(|text| text.map(str::to_owned));
            assert_eq!(texts, [const { None }; 6], "{moment:?}");
            assert_eq!(chat.reasoning(), "", "{moment:?}");
            assert!(!chat.is_generating() && !chat.can_retry(), "{moment:?}");
            assert!(!chat.is_draft_unsaved(), "{moment:?}");
        });
        assert_eq!(
            send_unavailable(&view, &visual).as_deref(),
            Some("Type a message to send it."),
            "{moment:?}"
        );
    }
}

#[gpui::test]
async fn showing_the_open_session_again_keeps_a_retried_reply_off_the_screen(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["New answer"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "r");
    wait_for_draft(&view, &mut visual, "New answer");

    click_row(&mut visual, &id);

    assert_eq!(
        shown_messages(&view, &visual),
        [(Role::User, "Question".to_owned())],
        "the reply being replaced stays off the screen"
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Question".to_owned()),
            (Role::Assistant, "New answer".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_message_is_stored_exactly_as_typed_including_its_outer_whitespace(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    type_message(&mut visual, "  indented code:\n    x = 1  ");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "  indented code:\n    x = 1  ".to_owned())
    );
}

#[gpui::test]
async fn switching_sessions_before_the_request_starts_sends_no_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Answer"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Other", 0), ("Busy", 0)]);
    let (view, mut visual) = open_chatting(cx, &format!("{}/v1", server.uri()), startup);
    let (release, holder) = hold_write_lock();
    type_message(&mut visual, "Please answer");
    press_enter(&mut visual);

    click_row(&mut visual, &ids[0]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |_| !stored_messages(&ids[1]).is_empty());
    type_message(&mut visual, "Next question");
    press_enter(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&ids[0]).len() == 2);

    assert_eq!(
        stored_messages(&ids[1]),
        [(Role::User, "Please answer".to_owned())],
        "the message is kept and no reply is started for it"
    );
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let completions: Vec<_> = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .collect();
    assert_eq!(completions.len(), 1, "only the second message is requested");
    assert!(
        String::from_utf8_lossy(&completions[0].body).contains("Next question"),
        "the one request is for the session now open"
    );
}

#[gpui::test]
async fn shift_enter_adds_a_line_and_enter_sends_every_line(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["ok"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    focus_composer(&mut visual);

    visual.simulate_input("first line");
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("second line");
    visual.run_until_parked();

    assert_eq!(composer_text(&view, &visual), "first line\nsecond line");
    assert_eq!(
        stored_messages(&id),
        Vec::new(),
        "shift-enter does not send"
    );

    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "first line\nsecond line".to_owned())
    );
    let requests = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded");
    let completion = requests
        .iter()
        .find(|request| request.url.path() == "/v1/completions")
        .expect("a completion was requested");
    assert!(
        String::from_utf8_lossy(&completion.body).contains("first line\\nsecond line"),
        "the whole message is in the prompt"
    );
}

fn scroll_list(visual: &mut VisualTestContext, delta_y: f32) {
    let list = rendered(visual, MESSAGE_LIST_SELECTOR).expect("the message list renders");
    visual.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
}

fn following(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_following())
}

fn at_bottom(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_at_bottom())
}

#[gpui::test]
async fn the_list_follows_new_text_only_while_it_is_at_the_bottom(cx: &mut TestAppContext) {
    let long_reply: Vec<String> = (0..120).map(|line| format!("line {line}\n")).collect();
    let more: Vec<String> = (0..40).map(|line| format!("more {line}\n")).collect();
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![long_reply, more]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Write a lot");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.contains("line 119"))
    });
    visual.run_until_parked();

    assert!(following(&view, &visual));
    assert!(at_bottom(&view, &visual), "the end of the reply is in view");

    scroll_list(&mut visual, 600.0);
    assert!(!following(&view, &visual), "scrolling up stops following");
    assert!(!at_bottom(&view, &visual));

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.contains("more 39"))
    });
    visual.run_until_parked();
    assert!(!following(&view, &visual));
    assert!(
        !at_bottom(&view, &visual),
        "new text does not pull the view away from what is being read"
    );

    scroll_list(&mut visual, -100_000.0);
    assert!(
        following(&view, &visual),
        "returning to the bottom resumes following"
    );
    assert!(at_bottom(&view, &visual));

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}
/// How the strip ends when no server reports a context size: with the default configured limit.
const DEFAULT_LIMIT_SUFFIX: &str = " / 131,072 tokens";

fn requests_to(runtime: &Runtime, server: &MockServer, request_path: &str) -> usize {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == request_path)
        .count()
}

#[gpui::test]
async fn a_server_probed_at_startup_gives_the_strip_its_context_size_and_tokenizer(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 1280);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();

    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[
            (Role::User, "one zebra"),
            (Role::Assistant, "zebra and zebra"),
        ],
    );

    wait_for_strip_reading(&view, &mut visual, "1,283 / 8,192 tokens");
    assert!(rendered(&mut visual, CONTEXT_STRIP_SELECTOR).is_some());
}

#[gpui::test]
async fn the_strip_names_the_configured_limit_when_it_is_smaller_than_the_servers(
    cx: &mut TestAppContext,
) {
    const SERVER_CONTEXT_SIZE: usize = 32_768;
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, SERVER_CONTEXT_SIZE, 11);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        summarization: SummarizationConfig {
            context_size: PROBED_CONTEXT_SIZE,
            ..SummarizationConfig::default()
        },
        ..Config::default()
    };

    let (view, mut visual, _) = open_chat_configured(cx, config, &mock_backend_url(&server), &[]);

    wait_until(&mut visual, |visual| {
        backend(&view, visual).context_size == Some(SERVER_CONTEXT_SIZE)
    });
    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");
}

#[gpui::test]
async fn the_strip_recounts_the_whole_prompt_as_the_draft_changes(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 0);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "one zebra"), (Role::Assistant, "noted")],
    );
    wait_for_strip_reading(&view, &mut visual, "1 / 8,192 tokens");

    type_message(&mut visual, "two zebra zebra");
    wait_for_strip_reading(&view, &mut visual, "3 / 8,192 tokens");

    visual.simulate_input(" zebra");
    wait_for_strip_reading(&view, &mut visual, "4 / 8,192 tokens");

    visual.simulate_keystrokes("ctrl-a backspace");
    wait_for_strip_reading(&view, &mut visual, "1 / 8,192 tokens");
}

#[gpui::test]
async fn a_session_with_history_is_counted_before_typing_and_again_when_another_opens(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let long_message = "a long story ".repeat(200);
    let (view, mut visual, id) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, long_message.as_str())],
    );
    assert_eq!(composer_text(&view, &visual), "");

    // The character estimate puts the 2600 characters of history above 700 tokens.
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count > 0) && strip.ends_with(DEFAULT_LIMIT_SUFFIX)
    });
    let with_history = context_strip(&view, &visual)
        .and_then(|strip| strip_count(&strip))
        .expect("the prompt is counted");
    assert!(with_history > 700, "{with_history}");

    new_blank_chat(&view, &mut visual);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| {
            view.open_session_id().is_some_and(|open| open != id)
        })
    });
    // The new chat holds no history, only what every prompt starts with.
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| (1..700).contains(&count))
    });
}

#[gpui::test]
async fn changing_the_server_url_in_settings_probes_the_new_server(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let first = probed_server(&runtime, PROBED_CONTEXT_SIZE, 11);
    let second = probed_server(&runtime, MOCK_CONTEXT_SIZE, 22);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&first), &[]);
    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");

    open_settings_at(&mut visual, Section::Connection);
    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        &mock_backend_url(&second),
    );
    keys(&mut visual, "escape");

    wait_for_strip_reading(&view, &mut visual, "22 / 4,096 tokens");
}

#[gpui::test]
async fn a_probe_of_a_replaced_server_is_ignored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let slow = runtime.block_on(MockServer::start());
    mock_models(&runtime, &slow, models_response());
    mock_props_and_tokenizer(&runtime, &slow, PROBED_CONTEXT_SIZE, 11);
    let held = HeldReplies::start(&runtime, &slow, |request| {
        request.starts_with("GET /v1/models ")
    });
    let fast = probed_server(&runtime, MOCK_CONTEXT_SIZE, 22);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &held.api_url, &[]);
    open_settings_at(&mut visual, Section::Connection);
    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        &mock_backend_url(&fast),
    );
    keys(&mut visual, "escape");
    wait_for_strip_reading(&view, &mut visual, "22 / 4,096 tokens");

    held.release();
    // The slow server's probe goes on to its last request, or ended already if the client's
    // timeout came before the release; nothing it reports may land.
    wait_until(&mut visual, |_| {
        held.abandoned() || requests_to(&runtime, &slow, "/props") > 0
    });
    for _ in 0..20 {
        visual.executor().advance_clock(COUNT_PAUSE);
        visual.run_until_parked();
        std::thread::sleep(WAIT_STEP);
    }
    assert_eq!(
        context_strip(&view, &visual).as_deref(),
        Some("22 / 4,096 tokens")
    );
    assert_eq!(
        backend(&view, &visual).context_size,
        Some(MOCK_CONTEXT_SIZE)
    );
}

#[gpui::test]
async fn a_setting_that_leaves_the_connection_alone_does_not_probe_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 11);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");

    open_settings(&mut visual);
    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    keys(&mut visual, "escape");

    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");
    assert_eq!(requests_to(&runtime, &server, "/v1/models"), 1);
}

#[gpui::test]
async fn a_tokenizer_that_stops_answering_leaves_an_estimate_until_a_probe_finds_it_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    let answering = Arc::new(AtomicBool::new(true));
    let still_answering = answering.clone();
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(move |request: &wiremock::Request| {
                if still_answering.load(Ordering::SeqCst) {
                    counted_words(request, 5000)
                } else {
                    ResponseTemplate::new(500)
                }
            })
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    wait_for_strip_reading(&view, &mut visual, "5,000 / 131,072 tokens");

    answering.store(false, Ordering::SeqCst);
    type_message(&mut visual, "hello");
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count < 5000)
    });
    let probes = requests_to(&runtime, &server, "/v1/models");

    answering.store(true, Ordering::SeqCst);
    visual.simulate_input(" again");

    wait_for_strip_reading(&view, &mut visual, "5,000 / 131,072 tokens");
    assert_eq!(requests_to(&runtime, &server, "/v1/models"), probes + 1);
}

#[gpui::test]
async fn a_server_down_at_startup_is_probed_again_at_the_next_count(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    let up = Arc::new(AtomicBool::new(false));
    let still_up = up.clone();
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(move |_: &wiremock::Request| {
                if still_up.load(Ordering::SeqCst) {
                    models_response()
                } else {
                    ResponseTemplate::new(503)
                }
            })
            .mount(&server),
    );
    mock_props_and_tokenizer(&runtime, &server, PROBED_CONTEXT_SIZE, 11);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    wait_until(&mut visual, |visual| {
        matches!(backend(&view, visual).model, ModelStatus::Failed(_))
    });

    up.store(true, Ordering::SeqCst);
    type_message(&mut visual, "hello");

    wait_for_strip_reading(&view, &mut visual, "11 / 8,192 tokens");
    assert_eq!(
        backend(&view, &visual).model,
        ModelStatus::Ready(MOCK_MODEL.to_owned())
    );
}

#[gpui::test]
async fn typing_while_the_server_is_down_probes_it_once_per_pause(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, ResponseTemplate::new(503));
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    let wait_for_failed_probe = |visual: &mut VisualTestContext| {
        wait_until(visual, |visual| {
            matches!(backend(&view, visual).model, ModelStatus::Failed(_))
        });
    };
    wait_for_failed_probe(&mut visual);
    wait_for_strip(&view, &mut visual, |strip| strip_count(strip).is_some());
    wait_for_failed_probe(&mut visual);

    // Each pause must probe, so a count may not hide that the probe it asked for failed.
    for _ in 0..2 {
        let probes = requests_to(&runtime, &server, "/v1/models");
        let counted = context_strip(&view, &visual);
        for _ in 0..20 {
            type_message(&mut visual, "a");
            wait_for_failed_probe(&mut visual);
        }
        wait_for_strip(&view, &mut visual, |strip| {
            Some(strip) != counted.as_deref()
        });
        wait_for_failed_probe(&mut visual);
        assert_eq!(
            requests_to(&runtime, &server, "/v1/models") - probes,
            1,
            "probes for 20 characters and one pause"
        );
    }
}

#[gpui::test]
async fn keyboard_only_unlock_create_send_stop_retry_and_switch_branches(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let partial = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("Location", format!("{}/completions", partial.api_url)),
            )
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_replies(&runtime, &server, &["The retried reply"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    let (view, mut visual) = open_chatting(cx, &format!("{}/v1", server.uri()), startup);

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("tab");
    activate_focused(&mut visual);
    wait_for_layout(&view, &mut visual);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
    assert!(listed_names(&view, &visual).is_empty());

    settle_stored_work(&mut visual);
    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.simulate_input("clear");
    activate_focused(&mut visual);
    assert!(listed_names(&view, &visual).is_empty());
    assert!(open_id(&view, &visual).is_none());
    assert!(shown_texts(&view, &visual).is_empty());

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[2]);
    visual.simulate_input("Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    assert_eq!(listed_names(&view, &visual).len(), 1);
    assert!(open_id(&view, &visual).is_some());
    assert!(rendered(&mut visual, STOP_SELECTOR).is_some());
    assert_eq!(shown_texts(&view, &visual), ["Tell a story"]);

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "A partial reply"]
    );
    assert!(rendered(&mut visual, SEND_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, STOP_SELECTOR), None);

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("down down tab");
    activate_focused(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "The retried reply"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("down down tab");
    activate_focused(&mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "A partial reply"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("1/2".to_owned())]
    );

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[1]);
    visual.simulate_keystrokes("up tab");
    let space = Keystroke {
        modifiers: Modifiers::none(),
        key: "space".to_owned(),
        key_char: None,
    };
    visual.simulate_event(KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    visual.simulate_event(KeyUpEvent { keystroke: space });
    settle_stored_work(&mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "The retried reply"]
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn a_message_naming_a_path_with_nothing_attached_is_sent_as_typed(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);

    submit(&mut visual, "compare @some/path.md with mine");
    wait_for_idle_chat(&view, &mut visual);

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("compare @some/path.md with mine"),
        "{}",
        prompts[0]
    );
    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "compare @some/path.md with mine".to_owned())
    );
}

fn send_in(view: &Entity<AppView>, visual: &mut VisualTestContext, session: &str, text: &str) {
    click_row(visual, session);
    type_message(visual, text);
    press_enter(visual);
    wait_for_idle_chat(view, visual);
}

#[gpui::test]
async fn each_turn_renders_the_linked_prompt_and_the_card_as_they_are_now(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = adamantine_app::data_dir::set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    db.update_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "Be brief.")
        .expect("Assistant is edited");
    db.update_system_prompt(ROLEPLAY_SYSTEM_PROMPT_ID, "Roleplay", "Be vivid.")
        .expect("Roleplay is edited");
    let ada = |description: &str, system_prompt: &str| CharacterCard {
        name: "Ada".to_owned(),
        description: description.to_owned(),
        system_prompt: system_prompt.to_owned(),
        ..CharacterCard::default()
    };
    let ada_id = db
        .insert_character(&ada("Counts numbers.", "{{original}} Stay {{char}}."))
        .expect("the card is stored");
    let charles = db
        .insert_persona(&PersonaFile {
            name: "Charles".to_owned(),
            persona: "Charles builds engines.".to_owned(),
        })
        .expect("the persona is stored");
    let plain = sessions_store::create_session(&mut db).expect("a session is created");
    let with_persona =
        sessions_store::create_session_with(&mut db, Some(&charles)).expect("a session is created");
    let character = sessions_store::create_chat(
        &mut db,
        &sessions_store::NewChat {
            character: &ada_id,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .expect("a session is created");
    drop(db);
    let startup = adamantine_gui::launch::acquire(&adamantine_gui::launch::Target::explicit(&dir));
    let (view, mut visual) = open_chatting(cx, &format!("{}/v1", server.uri()), startup);

    send_in(&view, &mut visual, &plain, "one");
    send_in(&view, &mut visual, &with_persona, "two");
    send_in(&view, &mut visual, &character, "three");
    Database::open(&dir.join("data.db"), None)
        .expect("the database opens")
        .update_character(&ada_id, &ada("Writes programs.", "Only {{char}}."))
        .expect("the card is edited");
    send_in(&view, &mut visual, &character, "four");

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 4, "{prompts:?}");
    assert_eq!(prompts[0], "[INST]Be brief.\n\none[/INST]");
    assert_eq!(
        prompts[1],
        "[INST]Be brief.\nCharles builds engines.\n\ntwo[/INST]"
    );
    assert_eq!(
        prompts[2],
        "[INST]Be vivid. Stay Ada.\nYou are Ada.\nCounts numbers.\n\nthree[/INST]"
    );
    assert!(
        prompts[3].starts_with("[INST]Only Ada.\nYou are Ada.\nWrites programs.\n\nthree[/INST]"),
        "{}",
        prompts[3]
    );
}
