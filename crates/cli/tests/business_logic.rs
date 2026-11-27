#[expect(
    dead_code,
    reason = "each test binary uses a different subset of common helpers"
)]
mod common;

use std::sync::Arc;

use adamantine_app::sessions::roll_back_provisional_group;
use adamantine_app::{probes, prompt, sessions};
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::{Message, MessageTree, Role, Session};
use adamantine_core::worldinfo::RuntimeWorldBook;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn empty_session() -> Session {
    Session {
        tree: MessageTree::new(),
        model: None,
        template: None,
        system_prompt: None,
        character: None,
        worldbooks: vec![],
        persona: None,
        scenario: None,
        characters: Vec::new(),
        chat_mode: adamantine_core::group_chat::ChatMode::default(),
        author_note: None,
    }
}

// ---------------------------------------------------------------------------
// build_effective_system_prompt
// ---------------------------------------------------------------------------

#[test]
fn build_effective_system_prompt_no_character() {
    let session = empty_session();
    // Without a db, there is no builtin prompt to load, so the result is None
    // when there is no session-level system_prompt and no persona.
    let result = prompt::build_effective_system_prompt(&session, None).unwrap();
    assert!(result.is_none());
}

#[test]
fn build_effective_system_prompt_custom_prompt_preserved_without_character() {
    let session = Session {
        system_prompt: Some("You are a helpful assistant.".to_owned()),
        character: None,
        ..empty_session()
    };
    let result = prompt::build_effective_system_prompt(&session, None).unwrap();
    assert_eq!(result.as_deref(), Some("You are a helpful assistant."));
}

// ---------------------------------------------------------------------------
// inject_loaded_worldbook_entries
// ---------------------------------------------------------------------------

#[test]
fn inject_worldbook_entries_requires_an_attached_character() {
    let worldbooks = [RuntimeWorldBook::from_worldbook(&common::worldbook(
        "lore",
        vec![common::worldbook_entry(
            vec!["dragon"],
            "Dragons hoard gold.",
        )],
    ))];
    let messages = [
        Message::new(Role::User, "Tell me about the dragon".to_owned()),
        Message::new(Role::Assistant, "Which one?".to_owned()),
    ];
    let refs: Vec<&Message> = messages.iter().collect();

    let injected =
        prompt::inject_loaded_worldbook_entries(&refs, Some("TestChar"), "User", &worldbooks);
    assert!(
        injected.iter().any(|m| m.content == "Dragons hoard gold."),
        "a keyword hit with a character attached must inject the entry"
    );

    let unchanged = prompt::inject_loaded_worldbook_entries(&refs, None, "User", &worldbooks);
    let contents: Vec<&str> = unchanged.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(contents, ["Tell me about the dragon", "Which one?"]);
}

#[test]
fn inject_worldbook_entries_empty_worldbooks_unchanged() {
    let messages = [
        Message::new(Role::User, "trigger_keyword".to_owned()),
        Message::new(Role::Assistant, "response".to_owned()),
    ];
    let refs: Vec<&Message> = messages.iter().collect();

    // No worldbooks, so messages pass through unchanged regardless of character.
    let result = prompt::inject_loaded_worldbook_entries(&refs, Some("TestChar"), "User", &[]);
    assert_eq!(result.len(), messages.len());
}

// ---------------------------------------------------------------------------
// Group chat creation rollback
// ---------------------------------------------------------------------------

#[test]
fn rollback_provisional_group_clears_session_state() {
    let mut session = Session {
        characters: vec![
            CharacterAttachment {
                slug: "alice".into(),
                talkativeness: 0.5,
                action_points: 0.0,
                spoke_this_round: false,
            },
            CharacterAttachment {
                slug: "bob".into(),
                talkativeness: 0.5,
                action_points: 0.0,
                spoke_this_round: false,
            },
        ],
        chat_mode: ChatMode::WeightedRandom,
        scenario: Some("partial".into()),
        ..Session::default()
    };
    session
        .tree
        .push(None, Message::new(Role::User, "hello".to_owned()));
    assert!(
        session.tree.head().is_some(),
        "precondition: tree must be non-empty before rollback"
    );
    roll_back_provisional_group(&mut session);
    assert!(
        session.characters.is_empty(),
        "rollback must clear character attachments"
    );
    assert_eq!(
        session.chat_mode,
        ChatMode::default(),
        "rollback must reset chat mode to default"
    );
    assert_eq!(session.scenario, None, "rollback must clear the scenario");
    assert!(
        session.tree.head().is_none(),
        "rollback must clear the message tree"
    );
}

#[test]
fn session_metadata_loads_without_interface_state() {
    let dir = common::temp_dir();
    let mut db = adamantine_storage::db::Database::open(&dir.path().join("data.db"), None).unwrap();
    let mut card = common::simple_character("Alice", "An adventurer.");
    card.author_note = Some(adamantine_core::author_note::AuthorNote {
        text: "Stay in character.".to_owned(),
        depth: 4,
        at_top: false,
    });
    db.insert_character("alice", &card).unwrap();
    db.insert_persona(
        "me",
        &adamantine_core::persona::PersonaFile {
            name: "Player".to_owned(),
            persona: "A traveller.".to_owned(),
        },
    )
    .unwrap();
    let session = Session {
        character: Some("Alice".to_owned()),
        characters: vec![
            CharacterAttachment::new("alice".to_owned()),
            CharacterAttachment::new("missing".to_owned()),
        ],
        persona: Some("me".to_owned()),
        ..common::linear_session(vec![common::user_msg("hello")])
    };
    db.insert_session("metadata", &session).unwrap();
    let cards = sessions::load_character_cards(&session, Some(&db));
    assert_eq!(cards.len(), 1);
    assert_eq!(cards["alice"].name, "Alice");
    let persona = sessions::load_active_persona(&session, Some(&db))
        .unwrap()
        .unwrap();
    assert_eq!(persona.name, "Player");
    assert_eq!(persona.persona, "A traveller.");
    assert!(
        sessions::load_active_card_author_note(&session, Some(&db))
            .unwrap()
            .is_some()
    );
    let save_mode = adamantine_core::session::SaveMode::Database {
        id: "metadata".to_owned(),
    };
    let entries = sessions::refresh_sidebar(&session, &save_mode, Some(&db), &cards);
    assert!(entries[0].is_new_chat);
    let entry = entries.iter().find(|entry| entry.id == "metadata").unwrap();
    assert_eq!(entry.display_name, "Alice, missing");
    assert_eq!(entry.message_count, Some(1));
    assert_eq!(entry.sidebar_preview.as_deref(), Some("  1 messages"));
    assert!(sessions::load_character_cards(&session, None).is_empty());
    assert!(
        sessions::load_active_persona(&session, None)
            .unwrap()
            .is_none()
    );
    assert!(
        sessions::load_active_card_author_note(&session, None)
            .unwrap()
            .is_none()
    );
}

enum ProbeMessage {
    Busy,
    Startup(probes::StartupEvent),
}

impl From<probes::StartupEvent> for ProbeMessage {
    fn from(event: probes::StartupEvent) -> Self {
        Self::Startup(event)
    }
}

#[tokio::test]
async fn startup_probes_preserve_event_order_and_wrapped_channel_backpressure() {
    let server = MockServer::start().await;
    let model_requested = Arc::new(tokio::sync::Notify::new());
    let model_signal = Arc::clone(&model_requested);
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(move |_request: &wiremock::Request| {
            model_signal.notify_one();
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "test-model"}]
            }))
        })
        .mount(&server)
        .await;
    let tokenizer_requested = Arc::new(tokio::sync::Notify::new());
    let tokenizer_signal = Arc::clone(&tokenizer_requested);
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(move |_request: &wiremock::Request| {
            tokenizer_signal.notify_one();
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"tokens": [1]}))
        })
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/props"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "default_generation_settings": {"n_ctx": 8192}
        })))
        .mount(&server)
        .await;
    let client = adamantine_protocol::client::ApiClient::new(
        &server.uri(),
        false,
        adamantine_core::config::Auth::None,
    );
    let (token_tx, _token_rx) = tokio::sync::mpsc::channel(8);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tx.send(ProbeMessage::Busy).await.unwrap();
    probes::spawn_startup_probes(client, token_tx, tx, None);
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        model_requested.notified(),
    )
    .await
    .expect("model probe must start");
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            tokenizer_requested.notified(),
        )
        .await
        .is_err(),
        "a full caller channel must block the next probe"
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        assert!(matches!(rx.recv().await, Some(ProbeMessage::Busy)));
        assert!(matches!(rx.recv().await, Some(ProbeMessage::Startup(probes::StartupEvent::ModelFetched(Ok(name)))) if name == "test-model"));
        assert!(matches!(rx.recv().await, Some(ProbeMessage::Startup(probes::StartupEvent::TokenizerReloaded(counter))) if !counter.is_heuristic()));
        assert!(matches!(rx.recv().await, Some(ProbeMessage::Startup(probes::StartupEvent::ServerContextSize(8192)))));
        assert!(rx.recv().await.is_none());
    }).await.expect("startup probes must finish");
}
