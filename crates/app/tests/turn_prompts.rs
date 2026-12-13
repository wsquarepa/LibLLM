//! The prompt of every [`Ask`] of a chat, for one fixed session with one character and one with a
//! group, against a wide and a tight context limit: sent as `golden/turn_prompts.txt` holds it,
//! and the same text counted and previewed.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::fmt::Write as _;
use std::path::PathBuf;

use adamantine_app::attachments::{Attachment, stored_attachment};
use adamantine_app::chat::turn::{Ask, Storing, Turn, read_prompt, run_turn};
use adamantine_app::chat::{
    ChatContext, SessionLane, StopHandle, TokenizerState, TurnOverrides, system_clock,
};
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_app::turn_prompt_preview::{PresetDraft, PreviewSource, read_preview};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::config::{Auth, FilesConfig, GroupChatConfig, SummarizationConfig};
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{
    Stored, builtin_context_presets, builtin_instruct_presets, builtin_reasoning_presets,
};
use adamantine_core::regex_rules::{RegexRule, Scope, Target};
use adamantine_core::sampling::SamplingOverrides;
use adamantine_core::session::{Message, NodeId, Role, Session};
use adamantine_core::worldinfo::{Entry, WorldBook};
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::{HeuristicTokenizer, TokenCounter, TokenizerBackend};
use adamantine_storage::db::Database;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SESSION: &str = "fixed";
const GOLDEN: &str = include_str!("golden/turn_prompts.txt");
/// Wide enough for the whole branch, and too tight for it.
const CONTEXT_LIMITS: [usize; 2] = [8192, 300];

/// The message with a file attached, and the reply to it.
const ASKED_WITH_FILE: NodeId = 3;
const FIRST_REPLY_TO_FILE: NodeId = 4;
/// A message, and the reply that ends the branch.
const LAST_ASKED: NodeId = 5;
const LAST_REPLY: NodeId = 6;

#[derive(Clone, Copy, Debug)]
enum Chat {
    Solo,
    Group,
}

struct Stage {
    _dir: TempDir,
    bob: CharacterId,
    ctx: ChatContext,
    server: MockServer,
}

fn card(name: &str, description: &str) -> CharacterCard {
    CharacterCard {
        name: name.to_owned(),
        description: description.to_owned(),
        personality: format!("{{{{char}}}} never hurries {{{{user}}}}, says {name}."),
        system_prompt: format!("Write as {{{{char}}}}, called {name}."),
        post_history_instructions: format!("Stay {{{{char}}}}, {name}."),
        author_note: Some(AuthorNote {
            text: format!("{name} hums."),
            depth: 1,
            at_top: false,
        }),
        ..CharacterCard::default()
    }
}

/// The session of `chat`, whose branch ends at `head`, on a server that answers every request.
async fn stage(chat: Chat, head: NodeId, context_limit: usize) -> Stage {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
    let alice = db
        .insert_character(&card("Alice", "A wandering bard."))
        .unwrap();
    let bob = db
        .insert_character(&card("Bob", "A grumpy dwarf."))
        .unwrap();
    let trav = db
        .insert_persona(&PersonaFile {
            name: "Trav".to_owned(),
            persona: "A traveller with a lantern.".to_owned(),
        })
        .unwrap();
    let lore = db
        .insert_worldbook(&WorldBook {
            name: "Lore".to_owned(),
            entries: vec![Entry {
                keys: vec!["moon".to_owned()],
                content: "The moon is green.".to_owned(),
                ..Entry::blank()
            }],
        })
        .unwrap();
    let member = |id: &CharacterId, action_points| CharacterAttachment {
        talkativeness: 1.0,
        action_points,
        ..CharacterAttachment::new(id.clone())
    };
    let mut session = Session {
        characters: match chat {
            Chat::Solo => vec![member(&alice, 0.)],
            Chat::Group => vec![member(&alice, 0.25), member(&bob, 0.75)],
        },
        chat_mode: ChatMode::ActionValue,
        persona: Some(trav),
        scenario: Some("A tavern at night.".to_owned()),
        worldbooks: vec![lore],
        author_note: Some(AuthorNote {
            text: "Keep it short.".to_owned(),
            depth: 3,
            at_top: false,
        }),
        ..Session::default()
    };
    let by = |speaker: &CharacterId, text: &str| Message {
        speaker: matches!(chat, Chat::Group).then(|| speaker.clone()),
        ..Message::new(Role::Assistant, text.to_owned())
    };
    let long = "It was a long and cold road up here. ".repeat(6);
    let mut parent = None;
    for message in [
        Message::new(Role::User, format!("Good evening, {{{{char}}}}. {long}")),
        by(&bob, &format!("Sit down, {{{{user}}}}. {long}")),
        Message::new(
            Role::System,
            build_snapshot_body("notes.txt", "The bridge is out."),
        ),
        Message::new(
            Role::User,
            "Read @notes.txt and tell me of the moon.".to_owned(),
        ),
        by(
            &alice,
            "<think>\nA song.\n</think>\nIt rose over the bridge.",
        ),
        Message::new(Role::User, "What colour was it, {{char}}?".to_owned()),
        by(&alice, "The colour of"),
    ] {
        parent = Some(session.tree.push(parent, message));
    }
    session.tree.set_head(Some(head));
    db.insert_session(SESSION, &session, None).unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                "data: {\"choices\":[{\"text\":\" old moss.\"}]}\n\ndata: [DONE]\n\n",
            ),
        )
        .mount(&server)
        .await;
    let ctx = ChatContext {
        database_path: dir.path().join("data.db"),
        database_key: None,
        client: ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None),
        instruct_preset: builtin(builtin_instruct_presets(), |preset| preset.name == "ChatML"),
        reasoning_preset: Some(builtin(builtin_reasoning_presets(), |preset| {
            preset.name == "DeepSeek"
        })),
        context_preset: builtin_context_presets().remove(0).preset,
        sampling_overrides: SamplingOverrides::default(),
        worldbooks: Vec::new(),
        regex: vec![RegexRule {
            name: "American".to_owned(),
            pattern: "colour".to_owned(),
            replacement: "color".to_owned(),
            scopes: [Scope::PromptSend].into(),
            targets: [Target::User, Target::Assistant].into(),
            enabled: true,
        }],
        files: FilesConfig::default(),
        context_limit,
        token_counter: counter(),
        clock: system_clock(),
        // What is fixed here is the prompt of the branch as it is, which condensing would change.
        summarization: SummarizationConfig {
            enabled: false,
            ..SummarizationConfig::default()
        },
        group_chat: GroupChatConfig::default(),
        file_summaries: SummariesInFlight::default(),
    };
    Stage {
        _dir: dir,
        bob,
        ctx,
        server,
    }
}

fn builtin<P>(presets: Vec<Stored<P>>, wanted: impl Fn(&P) -> bool) -> P {
    presets
        .into_iter()
        .map(|stored| stored.preset)
        .find(wanted)
        .unwrap()
}

fn counter() -> TokenCounter {
    TokenCounter::new_with_backend(TokenizerBackend::Heuristic(HeuristicTokenizer::standard()))
}

async fn attached(basename: &str, text: &str) -> Vec<Attachment> {
    vec![
        stored_attachment(
            basename.to_owned(),
            text.to_owned(),
            Some(1),
            1000,
            &counter(),
        )
        .await
        .unwrap(),
    ]
}

/// The stop strings and prompt of each completion request `server` received.
async fn requests(server: &MockServer) -> Vec<(String, String)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            let body: serde_json::Value = request.body_json().unwrap();
            (
                body["stop"].to_string(),
                body["prompt"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The text of the prompt `ask` would send, as the composer counts it and as the preview shows it
/// with the presets in use, and its token count.
async fn counted_and_previewed(ctx: &ChatContext, ask: Ask) -> (String, usize) {
    let turn = turn(ask);
    let prompt = read_prompt(ctx, &turn).unwrap();
    let tokens = prompt.token_count(TokenizerState::Answering, 0).await;
    let previewed = read_preview(
        ctx,
        &PreviewSource::CurrentChat(Box::new(turn)),
        &PresetDraft::Context(ctx.context_preset.clone()),
    )
    .unwrap()
    .render(TokenizerState::Answering)
    .await;
    let counted = prompt.segments(tokens.dropped);
    assert_eq!(
        (previewed.segments, previewed.tokens),
        (counted.clone(), tokens)
    );
    (counted.to_string(), tokens.count)
}

fn turn(ask: Ask) -> Turn {
    Turn {
        session_id: SESSION.to_owned(),
        ask,
        overrides: TurnOverrides::default(),
        storing: Storing::MessageFirst,
    }
}

/// Every request of `chat`, by name, with where the branch ends when it is made.
async fn asks(chat: Chat, stage: &Stage) -> Vec<(&'static str, NodeId, Ask)> {
    let text = |text: &str| text.to_owned();
    let mut asks = vec![
        (
            "send",
            LAST_REPLY,
            Ask::Send {
                text: text("Sing of the moon."),
                attachments: Vec::new(),
                speaker: None,
            },
        ),
        (
            "send with a file",
            LAST_REPLY,
            Ask::Send {
                text: text("And @song.txt?"),
                attachments: attached("song.txt", "La la.").await,
                speaker: None,
            },
        ),
        (
            "edit keeping the file",
            LAST_REPLY,
            Ask::Edit {
                node_id: ASKED_WITH_FILE,
                text: text("Read @notes.txt again."),
                attachments: attached("notes.txt", "The bridge is out.").await,
            },
        ),
        (
            "edit without the file",
            LAST_REPLY,
            Ask::Edit {
                node_id: ASKED_WITH_FILE,
                text: text("Never mind @notes.txt."),
                attachments: Vec::new(),
            },
        ),
        (
            "answer the last message",
            LAST_ASKED,
            Ask::Answer { speaker: None },
        ),
        (
            "retry the last reply",
            LAST_REPLY,
            Ask::RetryReply(LAST_REPLY),
        ),
        (
            "retry an earlier reply",
            LAST_REPLY,
            Ask::RetryReply(FIRST_REPLY_TO_FILE),
        ),
        ("continue", LAST_REPLY, Ask::Continue),
    ];
    if let Chat::Group = chat {
        asks.extend([
            (
                "send to a member",
                LAST_REPLY,
                Ask::Send {
                    text: text("Bob, the moon?"),
                    attachments: Vec::new(),
                    speaker: Some(stage.bob.clone()),
                },
            ),
            ("next round", LAST_REPLY, Ask::Answer { speaker: None }),
            (
                "ask a member",
                LAST_REPLY,
                Ask::Answer {
                    speaker: Some(stage.bob.clone()),
                },
            ),
        ]);
    }
    asks
}

#[tokio::test]
async fn every_ask_sends_the_prompt_it_always_has_and_that_is_the_one_counted_and_previewed() {
    let mut sent = String::new();
    for chat in [Chat::Solo, Chat::Group] {
        for context_limit in CONTEXT_LIMITS {
            let count = asks(chat, &stage(chat, LAST_REPLY, context_limit).await)
                .await
                .len();
            for index in 0..count {
                // Each request is made of a chat of its own, whose ids differ.
                let probe = stage(chat, LAST_REPLY, context_limit).await;
                let head = asks(chat, &probe).await[index].1;
                let stage = stage(chat, head, context_limit).await;
                let (name, _, ask) = asks(chat, &stage).await.swap_remove(index);
                let (shown, count) = counted_and_previewed(&stage.ctx, ask.clone()).await;
                let stop = StopHandle::default();
                let (work, mut events) =
                    run_turn(stage.ctx.clone(), turn(ask), SessionLane::default(), stop);
                tokio::spawn(work);
                while events.recv().await.is_some() {}
                let requests = requests(&stage.server).await;
                let first = &requests[0].1;
                assert_eq!(&shown, first, "{chat:?}, {name}, {context_limit} tokens");
                assert_eq!(count, HeuristicTokenizer::standard().count(first, 1));
                for (at, (stops, prompt)) in requests.iter().enumerate() {
                    writeln!(
                        sent,
                        "=== {chat:?}, {name}, {context_limit} tokens, request {}\n\
                         --- stop: {stops}\n{prompt}",
                        at + 1
                    )
                    .unwrap();
                }
            }
        }
    }
    if sent != GOLDEN {
        let got = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("turn_prompts.txt");
        std::fs::write(&got, &sent).unwrap();
        panic!(
            "the prompts sent are not golden/turn_prompts.txt: {}",
            got.display()
        );
    }
}
