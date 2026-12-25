//! What Enter does now, and that the line under the composer, Send and Ctrl/Cmd+Enter never say or
//! do anything else.

use adamantine_core::config::Config;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, OPEN_COMMAND_DRAWER_KEYS};
use adamantine_gui::chat_view::{
    COMMAND_NOTE_SELECTOR, COMPOSER_CARD_SELECTOR, CONTEXT_STRIP_SELECTOR, MESSAGE_LIST_SELECTOR,
    SEND_HINT_SELECTOR, SEND_SELECTOR, STOP_SELECTOR, edit_selector, previous_selector,
    retry_row_selector,
};
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use tokio::runtime::Runtime;

use crate::reply_failures::refuse_replies;
use crate::support::*;

const NOWHERE: &str = "http://127.0.0.1:9/v1";
const EMPTY: &str = "Type a message to send it.";
const REPLYING: &str = "Wait for the reply, or press Esc to stop it.";
const STORING: &str = "Wait for the reply to be saved.";
const MOVING_BRANCH: &str = "Wait for the other branch to open.";
const OPENING: &str = "Wait for the session to open.";
const EDIT_OPEN: &str = "Save or cancel the open edit first.";

/// Runs one task at a time until Send is refused for `reason`.
fn step_until_refused(view: &Entity<AppView>, visual: &mut VisualTestContext, reason: &str) {
    for _ in 0..WAIT_STEPS {
        if send_unavailable(view, visual).as_deref() == Some(reason) {
            return;
        }
        if !visual.executor().tick() {
            std::thread::sleep(WAIT_STEP);
        }
    }
    panic!("{reason:?} was never said");
}

#[gpui::test]
async fn enter_on_nothing_says_to_type_a_message(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, NOWHERE, &[]);
    for typed in ["", "  "] {
        type_message(&mut visual, typed);

        press_enter(&mut visual);

        assert_eq!(chat_note(&view, &visual).as_deref(), Some(EMPTY));
        assert_eq!(send_unavailable(&view, &visual).as_deref(), Some(EMPTY));
    }
}

#[gpui::test]
async fn enter_says_what_a_chat_that_cannot_ask_for_a_reply_lacks(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) =
        startup_with_deleted_character(&[(Role::User, "Hello"), (Role::Assistant, "Hi")], None);
    let (view, mut visual) = open_chatting(cx, NOWHERE, startup);
    for typed in ["Hello again", "/retry", "/continue"] {
        type_message(&mut visual, "");
        type_anew(&mut visual, typed);
        assert_refused(
            &view,
            &mut visual,
            "Choose a character: this session's was deleted.",
        );
    }

    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    visual.update(|_, cx| chat.update(cx, |chat, cx| chat.connect(None, cx)));
    for typed in ["Hello again", "/retry", "/continue"] {
        type_anew(&mut visual, typed);
        assert_refused(&view, &mut visual, "The app is not connected to a server.");
    }
}

#[gpui::test]
async fn enter_says_why_a_command_has_nothing_to_act_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, NOWHERE, &[]);
    focus_composer(&mut visual);
    for (typed, reason) in [
        ("/retry", "There is no reply to retry."),
        ("/continue", "There is no reply to continue."),
        ("/next", "/next works only in a group chat."),
        ("/next Bob", "/next works only in a group chat."),
        ("/frobnicate now", "Unknown command /frobnicate"),
    ] {
        type_anew(&mut visual, typed);
        assert_refused(&view, &mut visual, reason);
    }
    type_text(&mut visual, "!");
    assert_eq!(chat_note(&view, &visual), None, "typing dismisses the note");
}

#[gpui::test]
async fn enter_says_why_next_names_no_speaker_in_a_group(cx: &mut TestAppContext) {
    for (mode, typed, reason) in [
        (
            ChatMode::ActionValue,
            "/next Bob",
            "Type @ and a name to choose who speaks.",
        ),
        (
            ChatMode::Directed,
            "/next",
            "Type @ and a name to choose who speaks.",
        ),
    ] {
        let _data_dir = isolated_data_dir();
        let setup = GroupSetup {
            mode,
            ..GroupSetup::default()
        };
        let messages = [(Role::User, None, "Hi")];
        let (view, mut visual, _) =
            open_group_with(cx, Config::default(), NOWHERE, setup, &messages, None);
        type_message(&mut visual, typed);

        assert_refused(&view, &mut visual, reason);
    }
}

#[gpui::test]
async fn enter_says_to_finish_the_edit_that_a_command_would_take_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages = [(Role::User, "Hello"), (Role::Assistant, "Hi")];
    let (view, mut visual, _) = open_chat(cx, NOWHERE, &messages);
    click(&mut visual, leak(edit_selector(1)));
    visual.simulate_input(" there");
    type_message(&mut visual, "/retry");
    assert_refused(&view, &mut visual, EDIT_OPEN);

    let held = hold_write_lock();
    let editor = chat_value(&view, &visual, |chat, cx| chat.editor_text(cx));
    assert_eq!(editor.as_deref(), Some("Hi there"));
    click_unsettled(&mut visual, adamantine_gui::chat_view::EDITOR_SELECTOR);
    press_enter(&mut visual);
    for typed in ["And then?", "/retry"] {
        click_unsettled(&mut visual, COMPOSER_CARD_SELECTOR);
        type_message_unsettled(&mut visual, typed);
        assert_refused(&view, &mut visual, "Wait for the edit to be saved.");
    }
    store_what_waits(held, &mut visual);
    assert_eq!(
        chat_note(&view, &visual),
        None,
        "a reason goes once it no longer holds"
    );
}

#[gpui::test]
async fn a_changed_edit_is_the_reason_even_in_a_chat_that_cannot_answer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let messages = [
        (Role::User, "Hello"),
        (Role::Assistant, "Hi"),
        (Role::Assistant, "Again"),
    ];
    let (startup, _) = startup_with_deleted_character(&messages, None);
    let (view, mut visual) = open_chatting(cx, NOWHERE, startup);
    click(&mut visual, leak(edit_selector(1)));
    visual.simulate_input(" there");

    click(&mut visual, leak(edit_selector(2)));

    assert_eq!(chat_note(&view, &visual).as_deref(), Some(EDIT_OPEN));
}

/// [`type_anew`] once the composer has the focus, which leaves what is under way in flight.
fn type_message_unsettled(visual: &mut VisualTestContext, text: &str) {
    click_unsettled(visual, adamantine_gui::chat_view::COMPOSER_SELECTOR);
    type_anew(visual, text);
}

#[gpui::test]
async fn while_a_reply_streams_and_is_stored_enter_keeps_the_text_and_says_what_to_wait_for(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Say hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    for typed in ["", "And then?", "/continue"] {
        type_anew(&mut visual, typed);
        let alerts = spoken(&mut visual, "Alert");
        assert!(alerts.is_empty(), "typing ends the alert: {alerts:?}");
        assert_refused(&view, &mut visual, REPLYING);
    }

    type_anew(&mut visual, "And then?");
    stream.release();
    step_until_refused(&view, &mut visual, STORING);
    assert_eq!(send_hint(&view, &visual), STORING);
    visual.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").expect("enter parses"), cx);
    });
    // The reply is stored as soon as the app is let run, so the alert cannot be read here.
    assert_eq!(chat_note(&view, &visual), None);
    assert_eq!(send_hint(&view, &visual), STORING);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(composer_text(&view, &visual), "And then?");
    assert_eq!(chat_note(&view, &visual), None);
    assert_eq!(send_unavailable(&view, &visual), None);
}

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

/// The last reply stored is then another member's.
#[gpui::test]
async fn retry_asks_the_member_again_whose_stopped_reply_is_not_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for arrived in [Vec::new(), phase(&["Half a"])] {
        let is_refused = !arrived.is_empty();
        let stream = ScriptedStream::start(&runtime, vec![arrived]);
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
        if is_refused {
            wait_for_draft(&view, &mut visual, "Half a");
            refuse_replies();
        } else {
            wait_until(&mut visual, |visual| {
                let status = chat_value(&view, visual, |chat, cx| chat.writing_status(cx));
                status.is_some_and(|status| status.starts_with(BOB))
            });
        }

        submit(&mut visual, "/retry");
        wait_until(&mut visual, |_| stream.following_prompt().is_some());

        let prompt = stream.following_prompt().expect("a reply is asked for");
        assert!(prompt.contains("Welcome."), "{prompt}");
        assert!(prompt.trim_end().ends_with("Bob Builder:"), "{prompt}");
        assert_eq!(stored_messages(&id).len(), 2);
    }
}

#[gpui::test]
async fn the_modifier_and_send_take_the_highlighted_command_as_enter_does(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    let messages = [(Role::User, "Hello"), (Role::Assistant, "Hi")];
    for send_with_enter in [true, false] {
        for by_button in [false, true] {
            let server = start_mock_backend(&runtime);
            mount_replies(&runtime, &server, &["Hi again"]);
            let _data_dir = isolated_data_dir();
            let config = Config {
                composer: adamantine_core::config::ComposerConfig { send_with_enter },
                ..Config::default()
            };
            let (view, mut visual, _) = open_chat_showing(cx, &server, config, &messages);
            type_message(&mut visual, "/ret");
            assert!(drawer_open(&view, &visual));
            let hint = send_hint(&view, &visual);
            assert!(hint.ends_with("Enter to retry the reply"), "{hint}");

            if by_button {
                click(&mut visual, SEND_SELECTOR);
            } else {
                press(&mut visual, primary_enter());
            }
            wait_for_idle_chat(&view, &mut visual);

            let case = (send_with_enter, by_button);
            assert_eq!(chat_note(&view, &visual), None, "{case:?}");
            assert_eq!(
                shown_texts(&view, &visual),
                ["Hello", "Hi again"],
                "{case:?}"
            );
            assert_eq!(composer_text(&view, &visual), "", "{case:?}");
        }
    }
}

#[gpui::test]
async fn the_shortcut_lists_the_commands_over_a_message_and_keeps_it(cx: &mut TestAppContext) {
    const DRAFT: &str = "a half-written reply";
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["Hi again"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let messages = [(Role::User, "Hello"), (Role::Assistant, "Hi")];
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &messages);
    type_message(&mut visual, DRAFT);
    press(&mut visual, PANE_FOCUS_KEYS[0]);
    press(&mut visual, OPEN_COMMAND_DRAWER_KEYS);
    assert!(drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    press(&mut visual, "escape");
    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), DRAFT);

    press(&mut visual, OPEN_COMMAND_DRAWER_KEYS);
    assert_eq!(
        drawer_commands(&view, &visual),
        ["/retry", "/continue", "/clear"],
        "a Macro is typed in the composer"
    );
    assert_eq!(send_hint(&view, &visual), "Enter to retry the reply");
    press(&mut visual, "tab");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello", "Hi again"]);
    assert_eq!(composer_text(&view, &visual), DRAFT);
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn a_new_group_names_who_likely_replies_next_unless_it_is_a_draw(cx: &mut TestAppContext) {
    let ada_first = GroupSetup::default().members;
    let tied = [(0.5, 1.0), (0.5, 1.0)];
    for (mode, members, typed, hint) in [
        (
            ChatMode::ActionValue,
            ada_first,
            "Hello",
            "Enter to send, next is likely Ada Lovelace",
        ),
        (
            ChatMode::ActionValue,
            tied,
            "Hello",
            "Enter to send, next speaker picked at random",
        ),
        (
            ChatMode::WeightedRandom,
            tied,
            "Hello",
            "Enter to send, next speaker picked at random",
        ),
        (
            ChatMode::Directed,
            tied,
            "Hello",
            "Enter to send, then choose who speaks",
        ),
        (
            ChatMode::Directed,
            tied,
            "@bob",
            "Enter to insert Bob Builder",
        ),
    ] {
        let _data_dir = isolated_data_dir();
        let setup = GroupSetup {
            mode,
            members,
            ..GroupSetup::default()
        };
        let (view, mut visual, _) =
            open_group_with(cx, Config::default(), NOWHERE, setup, &[], None);
        type_message(&mut visual, typed);
        assert_eq!(send_hint(&view, &visual), hint);
        if typed == "@bob" {
            press_enter(&mut visual);
            assert_eq!(
                send_hint(&view, &visual),
                "Enter to send, next is Bob Builder"
            );
        }
    }
}

/// The hint and its reasons differ in length, and so does the count beside them, yet neither may
/// move the other or what is over them.
#[gpui::test]
async fn no_hint_and_no_reason_moves_anything(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for (width, height) in [(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (1200., 800.)] {
        let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
        visual.simulate_resize(size(px(width), px(height)));
        let places = |visual: &mut VisualTestContext| {
            draw_again(visual);
            let action =
                rendered(visual, SEND_SELECTOR).or_else(|| rendered(visual, STOP_SELECTOR));
            let hint = bounds_of(visual, SEND_HINT_SELECTOR);
            (
                bounds_of(visual, MESSAGE_LIST_SELECTOR),
                bounds_of(visual, COMPOSER_CARD_SELECTOR),
                action.expect("Send or Stop is shown"),
                bounds_of(visual, CONTEXT_STRIP_SELECTOR).origin,
                (hint.top(), hint.bottom(), hint.right()),
            )
        };
        let idle = places(&mut visual);
        let strip = context_strip(&view, &visual);
        focus_composer(&mut visual);
        for typed in ["/retry", "/frobnicate", "/next", "Hello"] {
            type_anew(&mut visual, typed);
            assert_eq!(places(&mut visual), idle, "{typed} at {width}");
        }
        press_enter(&mut visual);
        wait_for_draft(&view, &mut visual, "Once");
        assert_eq!(places(&mut visual), idle, "replying at {width}");
        press_enter(&mut visual);
        assert_eq!(places(&mut visual), idle, "refused at {width}");
        stream.release();
        wait_for_idle_chat(&view, &mut visual);
        wait_for_strip(&view, &mut visual, |counted| {
            Some(counted) != strip.as_deref()
        });
        assert_eq!(places(&mut visual), idle, "counted at {width}");
    }
}

/// The switch is stored before the panes show the branch it leads to, and a command that came in
/// between acted on the branch the user could not see.
#[gpui::test]
async fn nothing_is_asked_for_until_the_branch_switched_to_is_on_screen(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["alpha", "beta", " and omega"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &mock_backend_url(&server), &[]);
    send_message(&view, &mut visual, "Opening question");
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    click_unsettled(&mut visual, leak(previous_selector(1)));
    for typed in ["Next question", "/retry", "/continue"] {
        type_message_unsettled(&mut visual, typed);
        assert_refused(&view, &mut visual, MOVING_BRANCH);
    }

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    let on_screen = |visual: &VisualTestContext| shown_texts(&view, visual)[1].clone();
    let mut steps = 0;
    while on_screen(&visual) == "beta" {
        assert_eq!(
            send_unavailable(&view, &visual).as_deref(),
            Some(MOVING_BRANCH),
            "after {steps} steps"
        );
        if !visual.executor().tick() {
            std::thread::sleep(WAIT_STEP);
        }
        steps += 1;
        assert!(steps < WAIT_STEPS, "the branch never opened");
    }

    assert_eq!(on_screen(&visual), "alpha");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual),
        ["Opening question", "alpha and omega"]
    );
}

#[gpui::test]
async fn enter_says_to_wait_while_a_chat_is_opened(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Hello");
    let held = hold_write_lock();
    press_enter(&mut visual);
    visual.run_until_parked();

    assert_refused(&view, &mut visual, OPENING);

    store_what_waits(held, &mut visual);
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(chat_note(&view, &visual), None);
    wait_until(&mut visual, |visual| {
        shown_texts(&view, visual).first().map(String::as_str) == Some("Hello")
    });
}

/// The line under the composer says why Enter does nothing, so a card over the composer would say
/// it twice.
#[gpui::test]
async fn a_refusal_the_hint_already_says_announces_the_hint_and_opens_no_card(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, NOWHERE, &[]);

    submit(&mut visual, "/next");

    let said = "/next works only in a group chat.";
    assert_eq!(rendered(&mut visual, COMMAND_NOTE_SELECTOR), None);
    assert_eq!(
        spoken(&mut visual, "Alert"),
        [(said.to_owned(), String::new())]
    );

    type_message(&mut visual, "x");
    assert_eq!(spoken(&mut visual, "Alert"), []);

    // A reason that the line does not give still has its card, which is announced too.
    type_anew(&mut visual, "");
    press_enter(&mut visual);
    assert!(rendered(&mut visual, COMMAND_NOTE_SELECTOR).is_some());
    assert_eq!(
        spoken(&mut visual, "Alert"),
        [(EMPTY.to_owned(), String::new())]
    );
}

#[gpui::test]
async fn a_deleted_character_is_explained_by_the_banner_and_the_hint_alone(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) =
        startup_with_deleted_character(&[(Role::User, "Hello"), (Role::Assistant, "Hi")], None);
    let (view, mut visual) = open_chatting(cx, NOWHERE, startup);
    let reason = "Choose a character: this session's was deleted.";
    assert_eq!(send_hint(&view, &visual), reason);

    submit(&mut visual, "Hello again");

    assert_eq!(rendered(&mut visual, COMMAND_NOTE_SELECTOR), None);
    assert_eq!(
        spoken(&mut visual, "Alert"),
        [(reason.to_owned(), String::new())]
    );
}
