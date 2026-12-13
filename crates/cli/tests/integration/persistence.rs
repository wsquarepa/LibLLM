use crate::common;

use adamantine_core::crypto;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::{Role, Session};
use adamantine_storage::db::Database;

#[test]
fn session_encrypted_database_round_trip() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    let key = common::test_key(dir.path());

    let session = common::linear_session(vec![
        common::user_msg("secret question"),
        common::assistant_msg("secret answer"),
    ]);
    {
        let mut db = Database::open(&db_path, Some(&key)).expect("open encrypted db");
        db.insert_session("enc-1", &session, None)
            .expect("insert failed");
    }
    {
        let db = Database::open(&db_path, Some(&key)).expect("reopen encrypted db");
        let loaded = db.load_session("enc-1").expect("load failed");
        let messages = loaded.tree.branch_path();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "secret question");
        assert_eq!(messages[1].content, "secret answer");
    }
}

#[test]
fn session_wrong_key_rejected() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    let key_a = common::test_key(dir.path());

    let salt_b_path = dir.path().join(".salt_b");
    let salt_b = crypto::load_or_create_salt(&salt_b_path).expect("salt_b");
    let key_b = crypto::derive_key("different-passkey", &salt_b).expect("derive key_b");

    {
        let mut db = Database::open(&db_path, Some(&key_a)).expect("open with key_a");
        let session = common::linear_session(vec![common::user_msg("private")]);
        db.insert_session("wrong-key-1", &session, None)
            .expect("insert");
    }

    let result = Database::open(&db_path, Some(&key_b));
    assert!(result.is_err(), "opening with wrong key should fail");
}

#[test]
fn session_empty_round_trip() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    let mut db = Database::open(&db_path, None).expect("open db");

    let session = common::linear_session(vec![]);
    db.insert_session("empty-1", &session, None)
        .expect("insert empty");
    let loaded = db.load_session("empty-1").expect("load empty");

    assert_eq!(loaded.tree.branch_path().len(), 0);
    assert!(loaded.tree.head().is_none());
}

#[test]
fn role_summary_round_trip() {
    let role = Role::Summary;
    let serialized = role.to_string();
    assert_eq!(serialized, "summary");
    let deserialized: Role = serialized.parse().unwrap();
    assert_eq!(deserialized, role);
}

#[test]
fn group_session_scenario_and_chat_mode_round_trip() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    let mut db = Database::open(&db_path, None).expect("open db");
    let [alice, bob] = ["Alice", "Bob"].map(|name| {
        db.insert_character(&common::simple_character(name, ""))
            .expect("insert card")
    });

    let session = Session {
        characters: vec![
            CharacterAttachment {
                id: alice,
                talkativeness: 0.4,
                action_points: 0.0,
            },
            CharacterAttachment {
                id: bob,
                talkativeness: 0.6,
                action_points: 0.0,
            },
        ],
        chat_mode: ChatMode::ActionValue,
        scenario: Some("a tavern".to_owned()),
        ..Default::default()
    };

    db.insert_session("grp-scenario", &session, None)
        .expect("insert session with scenario");
    let loaded = db
        .load_session("grp-scenario")
        .expect("load session with scenario");

    assert_eq!(loaded.scenario.as_deref(), Some("a tavern"));
    assert!(matches!(loaded.chat_mode, ChatMode::ActionValue));
    assert!((loaded.characters[0].talkativeness - 0.4_f32).abs() < 1e-6);
    assert!((loaded.characters[1].talkativeness - 0.6_f32).abs() < 1e-6);
}
