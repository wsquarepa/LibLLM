#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use crate::common;

use std::process::{Command, Output};

use adamantine_app::sessions;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::Session;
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
    assert!(!out.status.success());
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
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("limited to"),
        "expected 'limited to' in stderr: {}",
        String::from_utf8_lossy(&out.stderr),
    );
}

#[test]
fn legacy_v4_solo_session_loads_with_v5_backfill() {
    let dir = temp_dir();
    let db_path = dir.path().join("sessions.db");

    // Open via Database::open, which runs all migrations and creates the current schema.
    let db = adamantine_storage::db::Database::open(&db_path, None).unwrap();

    let alice = db
        .insert_character(&common::simple_character("Alice", ""))
        .unwrap();

    // Insert a solo session using only the legacy columns. No session_characters row is
    // written, which emulates a session written by an older binary before migrations ran.
    db.execute_statement(&format!(
        "INSERT INTO sessions (id, character_id, created_at, updated_at) \
         VALUES ('legacy-solo', '{alice}', 'now', 'now')"
    ))
    .unwrap();

    // Confirm no session_characters row so load_session exercises the synthesis path.
    db.execute_statement("DELETE FROM session_characters WHERE session_id = 'legacy-solo'")
        .unwrap();

    let loaded = db.load_session("legacy-solo").unwrap();

    assert_eq!(
        loaded.characters.len(),
        1,
        "synthesis from sessions.character should produce one attachment"
    );
    assert_eq!(loaded.characters[0].id, alice);
    assert!(
        (loaded.characters[0].talkativeness - 1.0).abs() < 1e-6,
        "synthesized attachment must use talkativeness=1.0"
    );
    // sessions.character_id is preserved as the legacy mirror column.
    assert_eq!(loaded.character, Some(alice));
    // The column was originally added in v5 with DEFAULT 'round_robin'; v9 renames it but
    // preserves the default, so legacy sessions without an explicit value load as RoundRobin.
    assert!(matches!(loaded.chat_mode, ChatMode::RoundRobin));
}

#[test]
fn next_speaker_skips_spoken_characters_and_breaks_ties_by_attachment_order() {
    let dir = temp_dir();
    let db = adamantine_storage::db::Database::open(&dir.path().join("data.db"), None).unwrap();
    let mut session = Session {
        characters: ["Alice", "Bob", "Carol"]
            .into_iter()
            .map(|name| {
                CharacterAttachment::new(
                    db.insert_character(&common::simple_character(name, ""))
                        .unwrap(),
                )
            })
            .collect(),
        ..Session::default()
    };
    session.characters[0].spoke_this_round = true;
    session.characters[1].action_points = 10.0;
    session.characters[2].action_points = 10.0;
    let next = |session: &Session| sessions::predict_next_speaker(session, &db).unwrap();
    assert_eq!(next(&session).as_deref(), Some("Bob"));
    session.characters[1].spoke_this_round = true;
    assert_eq!(next(&session).as_deref(), Some("Carol"));
    session.characters[2].spoke_this_round = true;
    assert_eq!(next(&session), None);
    session.characters.truncate(1);
    session.characters[0].spoke_this_round = false;
    assert_eq!(next(&session), None);
}

/// A mock completions server whose every reply is `reply`.
async fn replying(reply: &str) -> wiremock::MockServer {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/completions"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_string(format!(
                "data: {}\n\ndata: [DONE]\n\n",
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

/// Seeds `data` with a group chat as 3.1.x stored it: Ada Lovelace and Bob in the cast, and a
/// reply from each of Ada and Gone Away, a member whose card no longer exists, holding its
/// speaker's name as the 3.x engine prefixed it.
fn seed_3x_group_with_prefixed_replies(data: &std::path::Path) {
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
             VALUES ('group', 2, 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('group', 'ada-lovelace', 0), ('group', 'Gone Away', 1), ('group', 'bob', 2);
             INSERT INTO messages (id, session_id, parent_id, role, content, timestamp,
                 speaker_slug)
             VALUES
                 (0, 'group', NULL, 'user', 'Hello, all.', 'then', NULL),
                 (1, 'group', 0, 'assistant', 'Ada Lovelace: Hello there.', 'then',
                     'ada-lovelace'),
                 (2, 'group', 1, 'assistant', 'Gone Away: Farewell.', 'then', 'Gone Away');",
        )
        .unwrap();
}

#[tokio::test]
async fn a_3x_group_reply_is_sent_after_its_speakers_name_once() {
    let ws = temp_dir();
    seed_3x_group_with_prefixed_replies(ws.path());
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
}
