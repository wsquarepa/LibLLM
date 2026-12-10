//! Group turns: sending in a group runs the turn chain, each reply under its speaker's header.

use std::cell::RefCell;
use std::rc::Rc;

use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_gui::chat_view::{
    ChatView, REPLYING_STATUS_SELECTOR, RETRY_SELECTOR, STOP_SELECTOR,
};
use gpui::{App, Entity, Hsla, TestAppContext, VisualTestContext, rgb};
use gpui_component::ActiveTheme as _;
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use adamantine_gui::app_view::AppView;

use crate::support::*;

/// Opens the app on a stored group of Ada Lovelace then Bob Builder in Action value mode, where
/// Ada speaks before Bob (see [`open_group_with`]).
fn open_group(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    messages: &[(Role, Option<&str>, &str)],
    theme: Option<serde_json::Value>,
) -> (Entity<AppView>, VisualTestContext, String) {
    open_group_with(cx, config, api_url, GroupSetup::default(), messages, theme)
}

/// The name and its colour in the header of row `index`.
fn header(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> (String, Option<Hsla>) {
    chat_value(view, visual, |chat, cx| {
        let header = chat
            .message_header(index, cx)
            .unwrap_or_else(|| panic!("row {index} has a header"));
        (header.name, header.name_colour)
    })
}

fn chat_reads<T>(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    read: impl FnOnce(&ChatView, &App) -> T,
) -> T {
    draw_again(visual);
    chat_value(view, visual, read)
}

/// The colour a member at cast position 0 and 1 takes in a theme that sets no speaker colour.
fn default_speaker_colours(visual: &mut VisualTestContext) -> [Hsla; 2] {
    visual.update(|_, cx| [cx.theme().colors.blue, cx.theme().colors.magenta])
}

#[gpui::test]
async fn a_chain_streams_each_speaker_under_their_own_header(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["I am {{char}}", "And I am {{char}}"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group(cx, Config::default(), &replies.api_url, &[], None);
    let [first, second] = default_speaker_colours(&mut visual);

    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "I am {{char}}");

    assert_eq!(header(&view, &visual, 1), (ADA.to_owned(), Some(first)));
    assert_eq!(
        chat_reads(&view, &mut visual, |chat, cx| chat
            .rendered_draft_text(cx)
            .map(|text| text.trim_end().to_owned())),
        Some("I am Ada Lovelace".to_owned())
    );
    assert_eq!(
        chat_reads(&view, &mut visual, |chat, _| chat.replying_announcement()),
        Some("Ada Lovelace is replying".to_owned())
    );
    assert!(rendered(&mut visual, REPLYING_STATUS_SELECTOR).is_some());

    replies.release();
    wait_for_draft(&view, &mut visual, "And I am {{char}}");

    assert_eq!(header(&view, &visual, 1), (ADA.to_owned(), Some(first)));
    assert_eq!(header(&view, &visual, 2), (BOB.to_owned(), Some(second)));
    assert_eq!(
        chat_reads(&view, &mut visual, |chat, cx| chat
            .rendered_draft_text(cx)
            .map(|text| text.trim_end().to_owned())),
        Some("And I am Bob Builder".to_owned())
    );
    assert_eq!(
        chat_reads(&view, &mut visual, |chat, _| chat.replying_announcement()),
        Some("Bob Builder is replying".to_owned())
    );
    assert!(rendered(&mut visual, REPLYING_STATUS_SELECTOR).is_some());

    replies.release();
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello both", "I am Ada Lovelace", "And I am Bob Builder"]
    );
    assert_eq!(header(&view, &visual, 1), (ADA.to_owned(), Some(first)));
    assert_eq!(header(&view, &visual, 2), (BOB.to_owned(), Some(second)));
    assert_ne!(first, second);
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, REPLYING_STATUS_SELECTOR), None);
}

#[gpui::test]
async fn stop_ends_the_chain_and_keeps_the_partial_reply_with_its_speaker(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Half a", "Never sent"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group(cx, Config::default(), &replies.api_url, &[], None);
    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "Half a");

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello both".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ]
    );
    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);
    assert_eq!(header(&view, &visual, 1).0, ADA);
    assert_eq!(replies.requests(), 1, "no other member starts");
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn stop_during_the_second_speaker_keeps_both_replies_with_their_speakers(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Whole", "Half b", "Never sent"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group(cx, Config::default(), &replies.api_url, &[], None);
    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "Whole");
    replies.release();
    wait_for_draft(&view, &mut visual, "Half b");

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello both".to_owned()),
            (Role::Assistant, "Whole".to_owned()),
            (Role::Assistant, "Half b".to_owned()),
        ]
    );
    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
    assert_eq!(header(&view, &visual, 2).0, BOB);
    assert_eq!(replies.requests(), 2, "no other turn starts");
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn a_stream_error_ends_the_chain_and_is_shown_as_for_a_solo_reply_with_a_retry_that_reruns_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("model crashed"))
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Again."])),
    );
    let _data_dir = isolated_data_dir();
    let api_url = mock_backend_url(&server);
    let (view, mut visual, id) = open_group(cx, Config::default(), &api_url, &[], None);

    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    let shown = chat_error(&view, &visual).expect("the failure is shown");
    assert!(
        shown.contains("HTTP status 500") && shown.contains("model crashed"),
        "{shown}"
    );
    assert_eq!(
        stored_messages(&id),
        [(Role::User, "Hello both".to_owned())]
    );
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());

    click(&mut visual, RETRY_SELECTOR);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 3);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
    assert_eq!(chat_error(&view, &visual), None);
    assert_eq!(completion_prompts(&runtime, &server).len(), 3);
}

#[gpui::test]
async fn a_custom_themes_speaker_colour_names_the_member_at_its_cast_position(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Speakers");
    let theme = json!({
        "name": "Speakers",
        "mode": "light",
        "colors": { "adamantine.speaker.2": "#123456" }
    });
    let (view, visual, _) = open_group(
        cx,
        config,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, None, "Hello both"),
            (Role::Assistant, Some(BOB), "Hi."),
        ],
        Some(theme),
    );

    assert_eq!(
        header(&view, &visual, 1),
        (BOB.to_owned(), Some(rgb(0x123456).into()))
    );
}

#[gpui::test]
async fn a_shown_reply_fills_char_with_its_own_speaker_and_the_users_message_keeps_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_group(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, None, "Hi {{char}}, I am {{user}}"),
            (Role::Assistant, Some(ADA), "I am {{char}}, {{user}}"),
            (Role::Assistant, Some(BOB), "And I am {{char}}"),
        ],
        None,
    );

    assert_eq!(
        shown_texts(&view, &visual),
        [
            "Hi {{char}}, I am Charles",
            "I am Ada Lovelace, Charles",
            "And I am Bob Builder",
        ]
    );
    assert_eq!(header(&view, &visual, 1).0, ADA);
    assert_eq!(header(&view, &visual, 2).0, BOB);
}

#[gpui::test]
async fn the_status_line_stays_from_the_chains_start_to_its_end(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["A1", "B1"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group(cx, Config::default(), &replies.api_url, &[], None);
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    let seen: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let record = seen.clone();
    let _recorded = visual.update(|_, cx| {
        cx.observe(&chat, move |chat, cx| {
            let chat = chat.read(cx);
            if chat.is_generating() {
                record.borrow_mut().push(chat.writing_status(cx));
            }
        })
    });

    send(&mut visual, "Hello both");
    wait_until(&mut visual, |visual| {
        replies.release();
        !is_generating(&view, visual)
    });

    let seen = seen.borrow();
    assert_eq!(
        seen.first(),
        Some(&Some("Choosing who speaks\u{2026} 0s".to_owned())),
        "before the chain names its first speaker"
    );
    assert!(
        seen.iter().all(Option::is_some),
        "the line never leaves while the chain runs: {seen:?}"
    );
    for name in [ADA, BOB] {
        let writing = format!("{name} is writing");
        assert!(
            seen.iter()
                .flatten()
                .any(|status| status.starts_with(&writing)),
            "{seen:?}"
        );
    }
}
