use crate::common;

use std::process::Command;

use adamantine_app::sessions;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::Session;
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
