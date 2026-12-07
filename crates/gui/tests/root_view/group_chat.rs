//! Group turns: sending in a group runs the turn chain, each reply under its speaker's header.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::{Message, Role, Session, generate_session_id};
use adamantine_gui::chat_view::{ChatView, STOP_SELECTOR};
use adamantine_gui::launch::{self, Target};
use gpui::{App, Entity, Hsla, TestAppContext, VisualTestContext, rgb};
use gpui_component::ActiveTheme as _;
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::ResponseTemplate;

use adamantine_gui::app_view::AppView;

use crate::support::*;

const ADA: &str = "Ada Lovelace";
const BOB: &str = "Bob Builder";

/// Opens the app, configured by `config` and pointed at `api_url`, on a stored group of Ada
/// Lovelace then Bob Builder, as Charles, in Action value mode, where Ada speaks before Bob. Its
/// branch is `messages`, each reply by the member it names. Returns the session's id.
fn open_group(
    cx: &mut TestAppContext,
    config: Config,
    api_url: &str,
    messages: &[(Role, Option<&str>, &str)],
    theme: Option<serde_json::Value>,
) -> (Entity<AppView>, VisualTestContext, String) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let ada = import_card(&db, ADA_CARD);
    let bob = import_card(&db, BOB_CARD);
    let charles = import_persona(&db, "Charles", "An inventor of engines.");
    let member = |id: &_, action_points| CharacterAttachment {
        action_points,
        ..CharacterAttachment::new(Clone::clone(id))
    };
    let mut session = Session {
        characters: vec![member(&ada, 0.0), member(&bob, 0.5)],
        chat_mode: ChatMode::ActionValue,
        persona: Some(charles),
        ..Session::default()
    };
    let mut parent = None;
    for (role, speaker, text) in messages {
        let speaker = speaker.map(|name| match name {
            ADA => ada.clone(),
            BOB => bob.clone(),
            other => panic!("no member is named {other:?}"),
        });
        let message = Message {
            speaker,
            ..Message::new(*role, (*text).to_owned())
        };
        parent = Some(session.tree.push(parent, message));
    }
    let id = generate_session_id();
    db.insert_session(&id, &session).expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    if let Some(theme) = theme {
        write_theme(theme);
    }
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, visual) = open_chatting_configured(cx, config, api_url, startup);
    (view, visual, id)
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

/// The names of the speakers the stored branch's replies record, in order.
fn stored_speakers(id: &str) -> Vec<Option<String>> {
    let db = stored_database();
    stored_session(id)
        .tree
        .branch_path()
        .into_iter()
        .filter(|message| message.role == Role::Assistant)
        .map(|message| {
            message
                .speaker
                .as_ref()
                .map(|speaker| db.load_character_name(speaker).expect("the name is read"))
        })
        .collect()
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
async fn a_stream_error_ends_the_chain_and_is_shown_as_for_a_solo_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("model crashed"),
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
