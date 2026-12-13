//! `admc -m` and the desktop app, given copies of one data directory and the same server: the
//! requests each makes for the same message, and what each stores of it.

use std::path::Path;
use std::sync::Arc;

use adamantine_app::chat::turn::{Ask, Storing, Turn, run_turn};
use adamantine_app::chat::{
    ChatConnection, ServerReports, SessionLane, StopHandle, TurnOverrides, system_clock,
};
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::probes::{StartupEvent, spawn_backend_probe};
use adamantine_app::sessions_store::{NewChat, create_chat};
use adamantine_app::settings::{ConnectionFlags, Environment, resolve_connection};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterCard;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::DEEPSEEK_REASONING_PRESET_ID;
use adamantine_core::regex_rules::{RegexRule, Scope, Target};
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingOverrides};
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::worldinfo::{Entry, WorldBook};
use adamantine_storage::db::Database;
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::common;

const SOLO: &str = "solo";
const GROUP: &str = "group";
const MESSAGE: &str = "And what colour is the moon, {{char}}?";
const THOUGHT: &str = "A song about it.";

/// A server whose tokenizer counts two bytes as a token, which is far from the estimate, whose
/// context holds `n_ctx` tokens, and whose replies think first and send the closing tag alone.
async fn server(n_ctx: usize) -> MockServer {
    let server = MockServer::start().await;
    let answers = [
        (
            Mock::given(method("GET")).and(path("/v1/models")),
            json!({ "data": [{ "id": "tiny" }] }),
        ),
        (
            Mock::given(method("GET")).and(path("/props")),
            json!({ "default_generation_settings": { "n_ctx": n_ctx } }),
        ),
        (
            Mock::given(method("POST"))
                .and(path("/v1/completions"))
                .and(body_partial_json(json!({ "stream": false }))),
            json!({ "choices": [{ "text": "They met on the road." }] }),
        ),
    ];
    for (request, answer) in answers {
        let answer = ResponseTemplate::new(200).set_body_json(answer);
        request.respond_with(answer).mount(&server).await;
    }
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(|request: &Request| {
            let body: Value = request.body_json().unwrap_or_default();
            let bytes = body["content"].as_str().unwrap_or_default().len();
            ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; bytes / 2] }))
        })
        .mount(&server)
        .await;
    let reply = json!({ "choices": [{ "text": format!("{THOUGHT}\n</think>\nIts colour?") }] });
    Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .and(body_partial_json(json!({ "stream": true })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!("data: {reply}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    server
}

/// Fills the plaintext data directory `data`: a chat with Ada and a group of Ada and Bob, with a
/// persona, an author's note, a global and an attached World book, and regex rules for what is
/// sent and what arrives.
fn fill(data: &Path, summarization: &str) -> anyhow::Result<()> {
    let mut db = Database::open(&data.join("data.db"), None)?;
    let mut characters = Vec::new();
    for name in ["Ada", "Bob"] {
        characters.push(db.insert_character(&CharacterCard {
            name: name.to_owned(),
            description: format!("{{{{char}}}} keeps the inn with {name}'s sister."),
            first_mes: "Come in, {{user}}.".to_owned(),
            post_history_instructions: "Stay {{char}}.".to_owned(),
            author_note: Some(AuthorNote {
                text: format!("{name} hums."),
                depth: 1,
                at_top: false,
            }),
            ..CharacterCard::default()
        })?);
    }
    let persona = db.insert_persona(&PersonaFile {
        name: "Trav".to_owned(),
        persona: "A traveller with a lantern.".to_owned(),
    })?;
    let book = |name: &str, key: &str| {
        db.insert_worldbook(&WorldBook {
            name: name.to_owned(),
            entries: vec![Entry {
                keys: vec![key.to_owned()],
                content: format!("The {key} is green."),
                ..Entry::blank()
            }],
        })
    };
    let (global, attached) = (book("Sky", "moon")?, book("Roads", "road")?);
    for (pattern, scope, target) in [
        ("colour", Scope::PromptSend, Target::User),
        ("colour", Scope::PromptRecv, Target::Assistant),
    ] {
        let rule = RegexRule {
            name: pattern.to_owned(),
            pattern: pattern.to_owned(),
            replacement: "color".to_owned(),
            scopes: [scope].into(),
            targets: [target].into(),
            enabled: true,
        };
        db.append_regex_rule(uuid::Uuid::new_v4(), &rule)?;
    }
    for (id, cast) in [(SOLO, &characters[..1]), (GROUP, &characters[..])] {
        let mut session = Session {
            characters: cast.iter().cloned().map(CharacterAttachment::new).collect(),
            chat_mode: ChatMode::RoundRobin,
            persona: Some(persona.clone()),
            scenario: Some("An inn at night.".to_owned()),
            worldbooks: vec![attached],
            author_note: Some(AuthorNote {
                text: "Keep it short.".to_owned(),
                depth: 2,
                at_top: false,
            }),
            ..Session::default()
        };
        for number in 1..=6 {
            let role = if number % 2 == 1 {
                Role::User
            } else {
                Role::Assistant
            };
            let text = format!("{number}. {}", "It was a long road up here. ".repeat(12));
            session
                .tree
                .push(session.tree.head(), Message::new(role, text));
        }
        db.insert_session(id, &session, None)?;
    }
    std::fs::write(
        data.join("config.toml"),
        format!(
            "worldbooks = [\"{global}\"]\nreasoning_preset = \"{DEEPSEEK_REASONING_PRESET_ID}\"\n\
             [summarization]\n{summarization}"
        ),
    )?;
    Ok(())
}

/// Has the desktop app send [`MESSAGE`] in session `id` of the data directory `data`: it asks the
/// server what it is, reads the config and the stored rules, and runs the turn.
async fn send_in_app(data: &Path, server: &MockServer, id: &str) -> anyhow::Result<()> {
    let config_path = data.join("config.toml");
    let config = adamantine_config::load_at(&config_path)?;
    let flags = ConnectionFlags {
        api_url: Some(format!("{}/v1", server.uri())),
        ..ConnectionFlags::default()
    };
    let client = resolve_connection(&config, &Environment::default(), &flags).build_client();
    let (probe, mut answers) = tokio::sync::mpsc::channel::<StartupEvent>(8);
    spawn_backend_probe(client.clone(), probe);
    let mut reports = ServerReports::default();
    while let Some(answer) = answers.recv().await {
        match answer {
            StartupEvent::ModelFetched(model) => drop(model?),
            StartupEvent::ServerContextSize(size) => reports.context_size = Some(size),
            StartupEvent::TokenizerReloaded(counter) => reports.token_counter = Some(counter),
        }
    }
    let database_path = data.join("data.db");
    let connection = ChatConnection {
        config_path,
        presets: Arc::new(PresetLibrary::load(&Database::open(&database_path, None)?)?),
        client,
        sampling_overrides: SamplingOverrides::default(),
        database_path,
        database_key: None,
        server: reports,
        clock: system_clock(),
        file_summaries: SummariesInFlight::default(),
    };
    let turn = Turn {
        session_id: id.to_owned(),
        ask: Ask::Send {
            text: MESSAGE.to_owned(),
            attachments: Vec::new(),
            speaker: None,
        },
        overrides: TurnOverrides::default(),
        storing: Storing::MessageFirst,
    };
    let (work, mut events) = run_turn(
        connection.read_context()?,
        turn,
        SessionLane::default(),
        StopHandle::default(),
    );
    tokio::spawn(work);
    while events.recv().await.is_some() {}
    Ok(())
}

/// Has `admc` send [`MESSAGE`] with `args`, and returns the session it names.
async fn send_in_admc(data: &Path, server: &MockServer, args: &[&str]) -> anyhow::Result<String> {
    let mut command = std::process::Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data)
        .args(["--no-encrypt", "--api-url", &format!("{}/v1", server.uri())])
        .args(["-m", MESSAGE])
        .args(args)
        .env_remove("ADAMANTINE_PASSKEY")
        .stdin(std::process::Stdio::null());
    let output = tokio::task::spawn_blocking(move || command.output()).await??;
    let stderr = String::from_utf8(output.stderr)?;
    anyhow::ensure!(output.status.success(), "{stderr}");
    let session = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Session: "));
    Ok(session
        .unwrap_or_else(|| panic!("no session in {stderr}"))
        .to_owned())
}

/// The bodies of the completion requests `server` received, in order: the summary's, when one was
/// asked for, then the reply's.
async fn completions(server: &MockServer) -> Vec<Value> {
    let requests = server.received_requests().await.unwrap_or_default();
    requests
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .filter_map(|request| request.body_json().ok())
        .collect()
}

/// The branch of session `id` without its times.
fn stored(data: &Path, id: &str) -> anyhow::Result<Vec<Message>> {
    let session = Database::open_for_reading(&data.join("data.db"), None)?.load_session(id)?;
    let branch = session.tree.branch_path().into_iter().cloned();
    Ok(branch
        .map(|message| Message {
            timestamp: String::new(),
            ..message
        })
        .collect())
}

#[tokio::test]
async fn admc_and_the_app_send_the_same_prompt_for_a_message_and_store_the_same()
-> anyhow::Result<()> {
    let mut differing = Vec::new();
    for (limit, summarization, n_ctx, requests) in [
        ("wide", "context_size = 100000\n", 100_000, 1),
        (
            "tight by the config",
            "context_size = 1100\nenabled = false\n",
            100_000,
            1,
        ),
        (
            "tight by the server",
            "context_size = 100000\nenabled = false\n",
            1100,
            1,
        ),
        (
            "condensed first",
            "context_size = 100000\nkeep_last = 2\n",
            1100,
            2,
        ),
    ] {
        for id in [SOLO, GROUP] {
            let case = format!("{id}, {limit}");
            let (admc, app) = (tempfile::tempdir()?, tempfile::tempdir()?);
            fill(admc.path(), summarization)?;
            for file in ["data.db", "config.toml"] {
                std::fs::copy(admc.path().join(file), app.path().join(file))?;
            }
            let (admc_server, app_server) = (server(n_ctx).await, server(n_ctx).await);

            send_in_admc(admc.path(), &admc_server, &["--continue", id]).await?;
            send_in_app(app.path(), &app_server, id).await?;

            let sent = completions(&app_server).await;
            assert_eq!(sent.len(), requests, "{case}");
            if completions(&admc_server).await != sent {
                differing.push(format!("{case}: sent"));
            }
            let kept = stored(app.path(), id)?;
            assert_eq!(
                kept.last().map(|reply| reply.content.as_str()),
                Some("<think>\nA song about it.\n</think>\nIts color?"),
                "{case}"
            );
            if stored(admc.path(), id)? != kept {
                differing.push(format!("{case}: stored"));
            }
        }
    }
    assert_eq!(differing, [""; 0]);
    Ok(())
}

#[tokio::test]
async fn admc_and_the_app_start_a_chat_with_the_same_prompt() -> anyhow::Result<()> {
    let (admc, app) = (tempfile::tempdir()?, tempfile::tempdir()?);
    for data in [&admc, &app] {
        fill(data.path(), "")?;
    }
    let (admc_server, app_server) = (server(100_000).await, server(100_000).await);
    let mut db = Database::open(&app.path().join("data.db"), None)?;
    let chat = NewChat {
        character: &common::character_named(&db, "Ada"),
        persona: Some(&common::persona_named(&db, "Trav")),
        sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
    };
    let in_app = create_chat(&mut db, &chat)?;

    let in_admc = send_in_admc(admc.path(), &admc_server, &["-c", "Ada", "-p", "Trav"]).await?;
    send_in_app(app.path(), &app_server, &in_app).await?;

    assert_eq!(
        completions(&admc_server).await,
        completions(&app_server).await
    );
    assert_eq!(stored(admc.path(), &in_admc)?, stored(app.path(), &in_app)?);
    Ok(())
}
