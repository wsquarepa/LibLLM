#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use crate::common;

use std::process::{Command, Output};

use adamantine_app::sessions::{self, NextSpeaker};
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::{Message, Role, Session};
use adamantine_storage::db::migrations::rewind::{OLDEST_REWINDABLE_VERSION, rewind_schema};
use common::{client_bin, import_card, import_persona, temp_dir};

fn workspace_with(chars: &[(&str, &str)], persona: Option<&str>) -> tempfile::TempDir {
    let ws = temp_dir();
    for (stem, name) in chars {
        import_card(ws.path(), stem, name);
    }
    if let Some(name) = persona {
        import_persona(ws.path(), name);
    }
    ws
}

#[test]
fn talkativeness_for_an_unknown_character_fails() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let out = Command::new(client_bin())
        .args(["-d", ws.path().to_str().unwrap(), "--no-encrypt"])
        .args(["-c", "alice", "-c", "bob", "-p", "me", "-m", "hello"])
        .args(["--talkativeness", "ghost=0.5"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ghost"),
        "expected 'ghost' in stderr: {}",
        String::from_utf8_lossy(&out.stderr),
    );
}

#[test]
fn over_cap_characters_fail() {
    let chars: Vec<(String, String)> = (0..9).map(|i| (format!("c{i}"), format!("C{i}"))).collect();
    let pairs: Vec<(&str, &str)> = chars
        .iter()
        .map(|(s, n)| (s.as_str(), n.as_str()))
        .collect();
    let ws = workspace_with(&pairs, Some("me"));

    let mut cmd = Command::new(client_bin());
    cmd.args(["-d", ws.path().to_str().unwrap(), "--no-encrypt"])
        .args(["-p", "me", "-m", "hello"]);
    for (name, _) in &chars {
        cmd.args(["-c", name.as_str()]);
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("2 to 8 members"),
        "expected '2 to 8 members' in stderr: {}",
        String::from_utf8_lossy(&out.stderr),
    );
}

#[test]
fn the_likely_next_speaker_follows_the_speaker_mode_and_is_never_a_muted_member() {
    let dir = temp_dir();
    let db = adamantine_storage::db::Database::open(&dir.path().join("data.db"), None).unwrap();
    let ids: Vec<_> = ["Alice", "Bob", "Carol"]
        .into_iter()
        .map(|name| {
            db.insert_character(&common::simple_character(name, ""))
                .unwrap()
        })
        .collect();
    let member = |index: usize, talkativeness, action_points| CharacterAttachment {
        id: ids[index].clone(),
        talkativeness,
        action_points,
    };
    let mut session = Session {
        characters: vec![
            member(0, 0.0, 0.0),
            member(1, 0.5, 10.0),
            member(2, 0.8, 5.0),
        ],
        ..Session::default()
    };
    let next = sessions::next_speaker;
    let carol = NextSpeaker::Likely(ids[2].clone());

    assert_eq!(next(&session), carol, "action value");
    session.chat_mode = ChatMode::WeightedRandom;
    assert_eq!(next(&session), carol, "weighted random");
    session.chat_mode = ChatMode::RoundRobin;
    let asked = session
        .tree
        .push(None, Message::new(Role::User, "Hi".to_owned()));
    session.tree.push(
        Some(asked),
        Message {
            speaker: Some(ids[1].clone()),
            ..Message::new(Role::Assistant, "Hello".to_owned())
        },
    );
    assert_eq!(next(&session), carol, "round robin");
    session.chat_mode = ChatMode::Directed;
    assert_eq!(next(&session), NextSpeaker::Nobody, "directed");
    session.chat_mode = ChatMode::ActionValue;
    session.characters[1].action_points = session.characters[2].action_points;
    assert_eq!(next(&session), NextSpeaker::Drawn, "a tie");
    session.characters.truncate(1);
    assert_eq!(next(&session), NextSpeaker::Nobody, "one character");
}

/// A mock completions server whose every reply is `reply`.
async fn replying(reply: &str) -> wiremock::MockServer {
    streaming(reply, "[DONE]").await
}

/// A server whose every completion streams `reply` and then the event `ending`.
async fn streaming(reply: &str, ending: &str) -> wiremock::MockServer {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/completions"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_string(format!(
                "data: {}\n\ndata: {ending}\n\n",
                serde_json::json!({ "choices": [{ "text": reply }] })
            )),
        )
        .mount(&server)
        .await;
    server
}

/// Runs `admc` in the plaintext data directory `data` against `server` with `args`.
async fn run(data: &std::path::Path, server: &wiremock::MockServer, args: &[&str]) -> Output {
    let mut command = Command::new(client_bin());
    command
        .args(["-d", data.to_str().unwrap(), "--no-encrypt"])
        .args(["--api-url", &server.uri()])
        .args(args)
        .env_remove("ADAMANTINE_PASSKEY")
        .stdin(std::process::Stdio::null());
    tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap()
}

/// The id of the session a successful run started, from its `Session:` line.
fn started_session(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    stderr
        .lines()
        .find_map(|line| line.strip_prefix("Session: "))
        .unwrap_or_else(|| panic!("no session line in: {stderr}"))
        .to_owned()
}

#[tokio::test]
async fn speaker_makes_that_member_reply_and_prints_the_reply_after_their_name() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Grr.").await;
    let group = started_session(
        &run(
            ws.path(),
            &server,
            &["-c", "alice", "-c", "bob", "-p", "me", "-m", "hello"],
        )
        .await,
    );

    let forced = run(
        ws.path(),
        &server,
        &["--continue", &group, "--speaker", "bob", "-m", "and you?"],
    )
    .await;

    assert!(
        forced.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&forced.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&forced.stdout), "Bob: Grr.\n");
}

#[tokio::test]
async fn speaker_outside_the_cast_or_in_a_solo_chat_exits_2() {
    let ws = workspace_with(
        &[("alice", "Alice"), ("bob", "Bob"), ("carol", "Carol")],
        Some("me"),
    );
    let server = replying("Hi.").await;
    let group = started_session(
        &run(
            ws.path(),
            &server,
            &["-c", "alice", "-c", "bob", "-p", "me", "-m", "hello"],
        )
        .await,
    );
    let solo = started_session(
        &run(
            ws.path(),
            &server,
            &["-c", "alice", "-p", "me", "-m", "hello"],
        )
        .await,
    );

    let outsider = run(
        ws.path(),
        &server,
        &["--continue", &group, "--speaker", "carol", "-m", "and you?"],
    )
    .await;
    let alone = run(
        ws.path(),
        &server,
        &["--continue", &solo, "--speaker", "alice", "-m", "and you?"],
    )
    .await;

    for (output, expected) in [
        (&outsider, "not in this group's cast"),
        (&alone, "group chat"),
    ] {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
        assert!(stderr.contains(expected), "stderr: {stderr}");
        assert!(output.stdout.is_empty());
    }
}

/// Seeds `data` with a group chat as 3.1.x stored it: Ada Lovelace and Bob in the cast, a reply
/// from each of Ada and Gone Away, a member whose card no longer exists, holding its speaker's
/// name as the 3.x engine prefixed it, a reply from Bob without it, and a reply that records no
/// speaker.
fn seed_3x_group_replies(data: &std::path::Path) {
    let db_path = data.join("data.db");
    drop(adamantine_storage::db::Database::open(&db_path, None).unwrap());
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    rewind_schema(&connection, OLDEST_REWINDABLE_VERSION).unwrap();
    connection
        .execute_batch(
            "INSERT INTO characters (slug, name, description, personality, scenario, first_mes,
                 mes_example, system_prompt, post_history_instructions, alternate_greetings,
                 created_at, updated_at)
             VALUES
                 ('ada-lovelace', 'Ada Lovelace', '', '', '', '', '', '', '', '[]', 'then', 'then'),
                 ('bob', 'Bob', '', '', '', '', '', '', '', '[]', 'then', 'then');
             INSERT INTO sessions (id, head_id, created_at, updated_at)
             VALUES ('group', 4, 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('group', 'ada-lovelace', 0), ('group', 'Gone Away', 1), ('group', 'bob', 2);
             INSERT INTO messages (id, session_id, parent_id, role, content, timestamp,
                 speaker_slug)
             VALUES
                 (0, 'group', NULL, 'user', 'Hello, all.', 'then', NULL),
                 (1, 'group', 0, 'assistant', 'Ada Lovelace: Hello there.', 'then',
                     'ada-lovelace'),
                 (2, 'group', 1, 'assistant', 'Gone Away: Farewell.', 'then', 'Gone Away'),
                 (3, 'group', 2, 'assistant', 'Plain.', 'then', 'bob'),
                 (4, 'group', 3, 'assistant', 'Someone: Unattributed.', 'then', NULL);",
        )
        .unwrap();
}

#[tokio::test]
async fn a_3x_group_reply_is_sent_after_its_speakers_name_once_and_one_without_a_speaker_as_stored()
{
    let ws = temp_dir();
    seed_3x_group_replies(ws.path());
    let server = replying("Grr.").await;

    let forced = run(
        ws.path(),
        &server,
        &["--continue", "group", "--speaker", "bob", "-m", "and you?"],
    )
    .await;

    assert!(
        forced.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&forced.stderr)
    );
    let requests = server.received_requests().await.unwrap();
    let request = requests
        .iter()
        .find(|request| request.url.path() == "/completions")
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    let prompt = body["prompt"].as_str().unwrap();
    for (name, reply) in [("Ada Lovelace", "Hello there."), ("Gone Away", "Farewell.")] {
        assert!(prompt.contains(&format!("{name}: {reply}")), "{prompt}");
        assert_eq!(prompt.matches(&format!("{name}: ")).count(), 1, "{prompt}");
    }
    assert!(prompt.contains("Bob: Plain."), "{prompt}");
    assert!(!prompt.contains("Bob: Bob: "), "{prompt}");
    assert_eq!(
        prompt.matches("Someone: Unattributed.").count(),
        1,
        "{prompt}"
    );
}

/// The stored session `id` of the plaintext data directory `data`.
fn stored(data: &std::path::Path, id: &str) -> Session {
    adamantine_storage::db::Database::open(&data.join("data.db"), None)
        .unwrap()
        .load_session(id)
        .unwrap()
}

#[tokio::test]
async fn a_message_to_a_new_group_runs_the_chain_and_prints_each_reply_after_its_speaker() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Grr.").await;

    let output = run(
        ws.path(),
        &server,
        &[
            "-c",
            "alice",
            "-c",
            "bob",
            "-p",
            "me",
            "--talkativeness",
            "alice=1,bob=0.5",
            "-m",
            "hello",
        ],
    )
    .await;

    let group = started_session(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Alice: Grr.\nBob: Grr.\n"
    );
    let session = stored(ws.path(), &group);
    let path = session.tree.branch_path();
    assert_eq!(
        path.len(),
        3,
        "the message and two replies, with no greeting"
    );
    assert_eq!(path[0].content, "hello");
}

#[tokio::test]
async fn an_empty_first_reply_in_a_new_group_names_the_session_that_keeps_the_message() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("").await;

    let output = run(
        ws.path(),
        &server,
        &["-c", "alice", "-c", "bob", "-p", "me", "-m", "hello"],
    )
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    let sessions = adamantine_storage::db::Database::open(&ws.path().join("data.db"), None)
        .unwrap()
        .list_sessions()
        .unwrap();
    let [group] = sessions.as_slice() else {
        panic!("one stored group, not {}", sessions.len());
    };
    assert!(stderr.contains(&group.id), "{stderr}");
    assert!(stderr.contains("empty"), "{stderr}");
    assert_eq!(
        stored(ws.path(), &group.id).tree.branch_path()[0].content,
        "hello"
    );
}

#[tokio::test]
async fn a_group_reply_that_breaks_off_is_stored_and_the_error_names_its_session() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = streaming("Half a", "{\"error\":{\"message\":\"model failed\"}}").await;

    let output = run(
        ws.path(),
        &server,
        &["-c", "alice", "-c", "bob", "-p", "me", "-m", "hello"],
    )
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    let sessions = adamantine_storage::db::Database::open(&ws.path().join("data.db"), None)
        .unwrap()
        .list_sessions()
        .unwrap();
    let [group] = sessions.as_slice() else {
        panic!("one stored group, not {}", sessions.len());
    };
    for part in [
        group.id.as_str(),
        "what arrived of it is stored",
        "model failed",
    ] {
        assert!(stderr.contains(part), "{stderr}");
    }
    let session = stored(ws.path(), &group.id);
    let contents: Vec<_> = session
        .tree
        .branch_path()
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(contents, ["hello", "Half a"]);
}

#[tokio::test]
async fn continuing_a_round_robin_group_runs_the_chain_from_the_next_member() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Hi.").await;
    let group = started_session(
        &run(
            ws.path(),
            &server,
            &[
                "-c",
                "alice",
                "-c",
                "bob",
                "-p",
                "me",
                "--chat-mode",
                "round-robin",
                "-m",
                "hello",
            ],
        )
        .await,
    );

    let continued = run(
        ws.path(),
        &server,
        &["--continue", &group, "-m", "and then?"],
    )
    .await;

    assert_eq!(started_session(&continued), group);
    assert_eq!(String::from_utf8_lossy(&continued.stdout), "Bob: Hi.\n");
}

#[tokio::test]
async fn continuing_an_empty_group_uses_and_stores_the_default_persona() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let persona = {
        let mut db =
            adamantine_storage::db::Database::open(&ws.path().join("data.db"), None).unwrap();
        let cast = ["Alice", "Bob"].map(|name| common::character_named(&db, name));
        let session = Session {
            characters: cast.into_iter().map(CharacterAttachment::new).collect(),
            chat_mode: ChatMode::RoundRobin,
            ..Session::default()
        };
        db.insert_session("empty", &session, None).unwrap();
        common::persona_named(&db, "me")
    };
    std::fs::write(
        ws.path().join("config.toml"),
        format!("default_persona = \"{persona}\"\n"),
    )
    .unwrap();
    let server = replying("Grr.").await;

    let output = run(
        ws.path(),
        &server,
        &["--continue", "empty", "-m", "I am {{user}}."],
    )
    .await;

    assert_eq!(started_session(&output), "empty");
    let sent = &prompts(&server).await[0];
    assert!(sent.contains("I am me."), "{sent}");
    assert_eq!(stored(ws.path(), "empty").persona, Some(persona));
}

#[tokio::test]
async fn speaker_on_a_newly_launched_group_forces_that_member() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Me first.").await;

    let output = run(
        ws.path(),
        &server,
        &[
            "-c",
            "alice",
            "-c",
            "bob",
            "-p",
            "me",
            "--speaker",
            "bob",
            "-m",
            "who speaks?",
        ],
    )
    .await;

    started_session(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Bob: Me first.\n");
}

#[tokio::test]
async fn directed_mode_without_a_speaker_posts_the_message_prints_no_reply_and_hints() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Hi.").await;

    let output = run(
        ws.path(),
        &server,
        &[
            "-c",
            "alice",
            "-c",
            "bob",
            "-p",
            "me",
            "--chat-mode",
            "directed",
            "-m",
            "hello",
        ],
    )
    .await;

    let group = started_session(&output);
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--speaker"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let session = stored(ws.path(), &group);
    let contents: Vec<&str> = session
        .tree
        .branch_path()
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(contents, ["hello"]);
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() != "/v1/completions"),
        "no reply is asked for"
    );
}

#[tokio::test]
async fn continuing_a_group_with_another_cast_persona_or_setting_exits_2_and_changes_nothing() {
    let ws = workspace_with(
        &[("alice", "Alice"), ("bob", "Bob"), ("carol", "Carol")],
        Some("me"),
    );
    import_persona(ws.path(), "you");
    let server = replying("Hi.").await;
    let group = started_session(
        &run(
            ws.path(),
            &server,
            &[
                "-c",
                "alice",
                "-c",
                "bob",
                "-p",
                "me",
                "--chat-mode",
                "directed",
                "-m",
                "hello",
            ],
        )
        .await,
    );
    let before = stored(ws.path(), &group).tree.node_count();

    let recast = run(
        ws.path(),
        &server,
        &[
            "--continue",
            &group,
            "-c",
            "alice",
            "-c",
            "carol",
            "-p",
            "me",
            "-m",
            "x",
        ],
    )
    .await;
    let repersona = run(
        ws.path(),
        &server,
        &["--continue", &group, "-p", "you", "-m", "x"],
    )
    .await;
    let mut refused = vec![recast, repersona];
    for (flag, value, kept) in [
        ("--scenario", "A cave.", "scenario"),
        ("--chat-mode", "round-robin", "speaker mode"),
        ("--talkativeness", "alice=0.9", "talkativeness"),
    ] {
        let output = run(
            ws.path(),
            &server,
            &["--continue", &group, flag, value, "-m", "x"],
        )
        .await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("keeps the {kept} it was created with"))
                && stderr.contains(flag),
            "{flag}: {stderr}"
        );
        refused.push(output);
    }

    for output in &refused {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
        assert!(output.stdout.is_empty());
    }
    assert_eq!(stored(ws.path(), &group).tree.node_count(), before);
}

#[tokio::test]
async fn an_invalid_group_cast_exits_2_naming_the_problem() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Hi.").await;
    let group = |extra: &[&'static str]| {
        let mut args = vec!["-p", "me", "-m", "hello"];
        args.extend_from_slice(extra);
        args
    };

    for (args, expected) in [
        (group(&["-c", "alice", "-c", "ghost"]), "ghost"),
        (group(&["-c", "alice", "-c", "ALICE"]), "Alice"),
        (
            group(&["-c", "alice", "-c", "bob", "--talkativeness", "bob=NaN"]),
            "finite",
        ),
        (
            group(&["-c", "alice", "-c", "bob", "--talkativeness", "bob=inf"]),
            "finite",
        ),
    ] {
        let output = run(ws.path(), &server, &args).await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// The prompt of every completion request `server` received, in order.
async fn prompts(server: &wiremock::MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/completions")
        .map(|request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            body["prompt"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[tokio::test]
async fn a_run_system_prompt_and_note_reach_every_group_turn_and_the_note_is_not_stored() {
    let ws = workspace_with(&[("alice", "Alice"), ("bob", "Bob")], Some("me"));
    let server = replying("Grr.").await;

    let output = run(
        ws.path(),
        &server,
        &[
            "-c",
            "alice",
            "-c",
            "bob",
            "-p",
            "me",
            "-r",
            "RUN-SYSTEM",
            "--note",
            "RUN-NOTE",
            "-m",
            "hello",
        ],
    )
    .await;

    let group = started_session(&output);
    let sent = prompts(&server).await;
    assert_eq!(sent.len(), 2, "both members reply: {sent:?}");
    for prompt in &sent {
        assert!(prompt.contains("RUN-SYSTEM"), "{prompt}");
        assert!(prompt.contains("RUN-NOTE"), "{prompt}");
    }
    assert_eq!(stored(ws.path(), &group).author_note, None);
}
