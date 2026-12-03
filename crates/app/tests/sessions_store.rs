#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::collections::HashMap;

use adamantine_app::display::DisplaySettings;
use adamantine_app::sessions_store::{
    SessionStoreError, create_session, delete_session, fork_session, list_sessions, open_session,
    rename_session,
};
use adamantine_app::{sampling_presets, session_prompt, system_prompts};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterCard;
use adamantine_core::character::CharacterId;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::persona::PersonaFile;
#[cfg(unix)]
use adamantine_core::preset::RAW_INSTRUCT_PRESET_ID;
use adamantine_core::preset::{
    DEEPSEEK_REASONING_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID, NamedPreset, OFF_REASONING_PRESET_ID,
    Stored, builtin_context_presets, builtin_instruct_presets,
};
use adamantine_core::sampling::{
    DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME, SamplingOverrides, SamplingParams,
};
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::worldinfo::WorldBook;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::db::migrations::rewind::rewind_schema;
use tempfile::TempDir;

/// Display settings with no rules and no reasoning preset.
fn plain() -> DisplaySettings {
    DisplaySettings::new(&[], None)
}

fn database() -> (TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    (dir, db)
}

fn session_with(character: Option<&CharacterId>, messages: &[&str]) -> Session {
    let mut session = Session {
        character: character.cloned(),
        ..Session::default()
    };
    let mut parent = None;
    for text in messages {
        parent = Some(
            session
                .tree
                .push(parent, Message::new(Role::User, (*text).to_owned())),
        );
    }
    session
}

fn card(name: &str) -> CharacterCard {
    CharacterCard {
        name: name.to_owned(),
        ..CharacterCard::default()
    }
}

#[test]
fn a_created_session_is_blank_and_persisted() {
    let (_dir, mut db) = database();

    let id = create_session(&mut db).unwrap();

    let listed = list_sessions(&db, &plain()).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].character, None);
    assert!(db.session_exists(&id).unwrap());
    assert_eq!(open_session(&db, &id).unwrap().tree.node_count(), 0);
}

#[test]
fn created_sessions_get_distinct_ids() {
    let (_dir, mut db) = database();

    let first = create_session(&mut db).unwrap();
    let second = create_session(&mut db).unwrap();

    assert_ne!(first, second);
}

#[test]
fn the_list_is_newest_first() {
    let (_dir, mut db) = database();
    let ids: Vec<String> = (0..3).map(|_| create_session(&mut db).unwrap()).collect();

    let listed: Vec<String> = list_sessions(&db, &plain())
        .unwrap()
        .into_iter()
        .map(|summary| summary.id)
        .collect();

    assert_eq!(listed, [ids[2].clone(), ids[1].clone(), ids[0].clone()]);
}

#[test]
fn the_list_names_the_character_by_its_card_name() {
    let (_dir, mut db) = database();
    let alice = db.insert_character(&card("Alice the Brave")).unwrap();
    db.insert_session("with-card", &session_with(Some(&alice), &["hi"]))
        .unwrap();

    let listed = list_sessions(&db, &plain()).unwrap();

    assert_eq!(listed[0].character.as_deref(), Some("Alice the Brave"));
}

#[test]
fn renaming_trims_and_persists() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();

    rename_session(&db, &id, "  Dragon plans \n").unwrap();

    assert_eq!(
        list_sessions(&db, &plain()).unwrap()[0].name,
        "Dragon plans"
    );
}

#[test]
fn a_rename_survives_the_session_being_saved_again() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();
    rename_session(&db, &id, "Kept").unwrap();

    let session = open_session(&db, &id).unwrap();
    db.save_session(&id, &session).unwrap();

    assert_eq!(list_sessions(&db, &plain()).unwrap()[0].name, "Kept");
}

#[test]
fn renaming_to_nothing_is_refused_and_changes_nothing() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();
    let before = list_sessions(&db, &plain()).unwrap()[0].name.clone();

    for blank in ["", "   ", "\t\n"] {
        let error = rename_session(&db, &id, blank).unwrap_err();
        assert!(matches!(error, SessionStoreError::EmptyName), "{error:?}");
    }

    assert_eq!(list_sessions(&db, &plain()).unwrap()[0].name, before);
}

#[test]
fn renaming_a_missing_session_names_the_id() {
    let (_dir, db) = database();

    let error = rename_session(&db, "missing", "Name").unwrap_err();

    assert!(
        matches!(&error, SessionStoreError::NotFound { id } if id == "missing"),
        "{error:?}"
    );
    assert!(error.to_string().contains("missing"));
}

#[test]
fn deleting_removes_the_session_and_its_messages() {
    let (_dir, mut db) = database();
    db.insert_session("gone", &session_with(None, &["a", "b"]))
        .unwrap();
    let kept = create_session(&mut db).unwrap();

    delete_session(&db, "gone").unwrap();

    let listed = list_sessions(&db, &plain()).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, kept);
    assert!(matches!(
        open_session(&db, "gone"),
        Err(SessionStoreError::NotFound { .. })
    ));
}

#[test]
fn deleting_a_missing_session_names_the_id() {
    let (_dir, db) = database();

    let error = delete_session(&db, "missing").unwrap_err();

    assert!(
        matches!(&error, SessionStoreError::NotFound { id } if id == "missing"),
        "{error:?}"
    );
}

#[test]
fn opening_returns_the_stored_session() {
    let (_dir, mut db) = database();
    let alice = db.insert_character(&card("Alice")).unwrap();
    db.insert_session("chat", &session_with(Some(&alice), &["one", "two"]))
        .unwrap();

    let session = open_session(&db, "chat").unwrap();

    assert_eq!(session.tree.node_count(), 2);
    assert_eq!(session.character, Some(alice));
}

#[test]
fn opening_a_missing_session_names_the_id() {
    let (_dir, db) = database();

    let error = open_session(&db, "missing").unwrap_err();

    assert!(
        matches!(&error, SessionStoreError::NotFound { id } if id == "missing"),
        "{error:?}"
    );
}

#[test]
fn operations_persist_across_reopening_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let id = {
        let mut db = Database::open(&path, None).unwrap();
        let id = create_session(&mut db).unwrap();
        rename_session(&db, &id, "Kept").unwrap();
        id
    };

    let db = Database::open(&path, None).unwrap();

    let listed = list_sessions(&db, &plain()).unwrap();
    assert_eq!(
        (listed[0].id.as_str(), listed[0].name.as_str()),
        (id.as_str(), "Kept")
    );
}

/// A message of `role`, whose replies `speaker` writes.
fn said(role: Role, content: &str, second: u32, speaker: &CharacterId) -> Message {
    Message {
        role,
        content: content.to_owned(),
        timestamp: format!("2020-03-04T12:00:{second:02}Z"),
        thought_seconds: (role == Role::Assistant).then_some(second),
        speaker: (role == Role::Assistant).then(|| speaker.clone()),
        pre_turn_action_points: (role == Role::Assistant)
            .then(|| format!("{{\"{speaker}\":{second}}}")),
    }
}

/// Stores `branched`, whose messages are, by id: 0 an attached file; 1 and 2 two replies to it,
/// the second with its thinking; 3 a follow-up to reply 2; 4 the reply to the follow-up; 5 a
/// follow-up to reply 1, which is the head.
fn store_branched_session(db: &mut Database) {
    let alice = db.insert_character(&card("Alice")).unwrap();
    let said = |role, content, second| said(role, content, second, &alice);
    let mut session = Session::default();
    let attached = build_snapshot_body("notes.md", "notes");
    let file = session.tree.push(None, said(Role::System, &attached, 0));
    let first = session
        .tree
        .push(Some(file), said(Role::Assistant, "first reply", 1));
    let second = session.tree.push(
        Some(file),
        said(Role::Assistant, "<think>hm</think>second reply", 2),
    );
    let follow_up = session
        .tree
        .push(Some(second), said(Role::User, "follow-up", 3));
    session
        .tree
        .push(Some(follow_up), said(Role::Assistant, "later reply", 4));
    session
        .tree
        .push(Some(first), said(Role::User, "other branch", 5));
    db.insert_session("branched", &session).unwrap();
}

#[test]
fn a_fork_holds_only_the_branch_path_to_the_message_as_stored() {
    let (_dir, mut db) = database();
    store_branched_session(&mut db);
    let original = open_session(&db, "branched").unwrap();

    let fork = fork_session(&mut db, "branched", 3).unwrap();

    let forked = open_session(&db, &fork).unwrap();
    let expected = [0, 2, 3].map(|id| &original.tree.node(id).unwrap().message);
    assert_eq!(
        serde_json::to_value(forked.tree.branch_path()).unwrap(),
        serde_json::to_value(expected).unwrap(),
    );
    assert_eq!(forked.tree.node_count(), 3, "no sibling and nothing later");
    assert_eq!(forked.tree.head(), Some(2));
}

/// A session whose every setting and link differs from a new session's, named "Dragon plans".
fn store_configured_session(db: &mut Database) -> uuid::Uuid {
    let worldbooks = ["Dragons", "Maps"].map(|name| {
        db.insert_worldbook(&WorldBook {
            name: name.to_owned(),
            entries: Vec::new(),
        })
        .unwrap()
    });
    let mut session = Session {
        model: Some("test-model".to_owned()),
        template: Some("chatml".to_owned()),
        persona: Some(
            db.insert_persona(&PersonaFile {
                name: "Charles".to_owned(),
                persona: String::new(),
            })
            .unwrap(),
        ),
        worldbooks: worldbooks.to_vec(),
        scenario: Some("A cave.".to_owned()),
        characters: vec![
            CharacterAttachment {
                talkativeness: 0.25,
                action_points: 3.0,
                ..CharacterAttachment::new(db.insert_character(&card("Alice")).unwrap())
            },
            CharacterAttachment::new(db.insert_character(&card("Bob")).unwrap()),
        ],
        chat_mode: ChatMode::Directed,
        author_note: Some(AuthorNote {
            text: "Stay terse.".to_owned(),
            depth: 2,
            at_top: true,
        }),
        ..Session::default()
    };
    session
        .tree
        .push(None, Message::new(Role::User, "hello".to_owned()));
    db.insert_session("configured", &session).unwrap();
    rename_session(db, "configured", "Dragon plans").unwrap();
    let preset = sampling_presets::create(db, "Terse", &SamplingParams::default()).unwrap();
    sampling_presets::set_for_session(db, "configured", preset).unwrap();
    let prompt = system_prompts::create(db, "Terse prompt", "Be terse.").unwrap();
    session_prompt::set_for_session(db, "configured", prompt).unwrap();
    preset
}

/// Everything of a session but its messages.
fn settings_of(session: &Session) -> String {
    let Session {
        tree: _,
        model,
        template,
        character,
        worldbooks,
        persona,
        scenario,
        characters,
        chat_mode,
        author_note,
    } = session;
    format!(
        "{:?}",
        (
            model,
            template,
            character,
            worldbooks,
            persona,
            scenario,
            characters,
            chat_mode,
            author_note,
        )
    )
}

#[test]
fn a_fork_keeps_the_originals_character_persona_presets_and_settings() {
    let (_dir, mut db) = database();
    let preset = store_configured_session(&mut db);

    let fork = fork_session(&mut db, "configured", 0).unwrap();

    assert_eq!(
        settings_of(&open_session(&db, &fork).unwrap()),
        settings_of(&open_session(&db, "configured").unwrap()),
    );
    assert_eq!(
        sampling_presets::for_session(&db, &fork).unwrap().id,
        preset
    );
    assert_eq!(
        db.session_system_prompt(&fork).unwrap().name,
        "Terse prompt"
    );
}

#[test]
fn a_fork_of_a_solo_chat_keeps_its_character() {
    let (_dir, mut db) = database();
    let alice = db.insert_character(&card("Alice")).unwrap();
    db.insert_session("solo", &session_with(Some(&alice), &["hi"]))
        .unwrap();

    let fork = fork_session(&mut db, "solo", 0).unwrap();

    let listed = list_sessions(&db, &plain()).unwrap();
    assert_eq!(listed[0].id, fork, "the fork is the most recently active");
    assert_eq!(listed[0].character.as_deref(), Some("Alice"));
    assert_eq!(open_session(&db, &fork).unwrap().character, Some(alice));
}

#[test]
fn a_fork_is_named_after_the_original_and_keeps_that_name_when_saved() {
    let (_dir, mut db) = database();
    store_configured_session(&mut db);

    let fork = fork_session(&mut db, "configured", 0).unwrap();
    let saved = open_session(&db, &fork).unwrap();
    db.save_session(&fork, &saved).unwrap();
    let fork_of_fork = fork_session(&mut db, &fork, 0).unwrap();

    let names: HashMap<String, String> = list_sessions(&db, &plain())
        .unwrap()
        .into_iter()
        .map(|summary| (summary.id, summary.name))
        .collect();
    assert_eq!(names[&fork], "Dragon plans (fork)");
    assert_eq!(names[&fork_of_fork], "Dragon plans (fork) (fork)");
}

#[test]
fn a_fork_of_a_session_the_user_never_named_is_named_after_its_listed_name() {
    let (_dir, mut db) = database();
    db.insert_session("unnamed", &session_with(None, &["hi"]))
        .unwrap();

    let fork = fork_session(&mut db, "unnamed", 0).unwrap();

    let listed = list_sessions(&db, &plain()).unwrap();
    assert_eq!(
        (listed[0].id.as_str(), listed[0].name.as_str()),
        (fork.as_str(), "Assistant (fork)")
    );
}

/// The stored session as a whole: its settings, links, messages, branch choices and head.
fn whole_session(db: &Database, id: &str) -> (String, serde_json::Value, String) {
    let session = open_session(db, id).unwrap();
    (
        settings_of(&session),
        serde_json::to_value(&session.tree).unwrap(),
        sampling_presets::for_session(db, id).unwrap().name,
    )
}

#[test]
fn forking_leaves_the_original_unchanged() {
    let (_dir, mut db) = database();
    store_branched_session(&mut db);
    let before = whole_session(&db, "branched");
    let listed_before = list_sessions(&db, &plain()).unwrap();

    fork_session(&mut db, "branched", 2).unwrap();

    assert_eq!(whole_session(&db, "branched"), before);
    let listed_after = list_sessions(&db, &plain()).unwrap();
    assert_eq!(listed_after.len(), 2);
    assert!(listed_after.contains(&listed_before[0]));
}

#[test]
fn forking_from_something_that_is_not_stored_names_it_and_stores_nothing() {
    let (_dir, mut db) = database();
    store_branched_session(&mut db);

    let session = fork_session(&mut db, "missing", 0).unwrap_err();
    let message = fork_session(&mut db, "branched", 6).unwrap_err();

    assert!(
        matches!(&session, SessionStoreError::NotFound { id } if id == "missing"),
        "{session:?}"
    );
    assert!(
        matches!(
            &message,
            SessionStoreError::MessageNotFound { session_id, node_id: 6 }
                if session_id == "branched"
        ),
        "{message:?}"
    );
    assert_eq!(list_sessions(&db, &plain()).unwrap().len(), 1);
}

fn alpaca_id() -> uuid::Uuid {
    id_named(&builtin_instruct_presets(), "Alpaca")
}

/// Leaves the database at `db_path` as a schema v12 build would, holding one session `legacy`.
fn rewind_to_schema_v12(db_path: &std::path::Path, key: Option<&DerivedKey>) {
    drop(Database::open(db_path, key).unwrap());
    let connection = rusqlite::Connection::open(db_path).unwrap();
    if let Some(key) = key {
        connection.execute_batch(&key.key_pragma()).unwrap();
    }
    rewind_schema(&connection, 12).unwrap();
    connection
        .execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('legacy', 'now', 'now')",
            [],
        )
        .unwrap();
}

#[test]
fn opening_a_v12_directory_migrates_sampling_and_backfills_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        "instruct_preset = \"Alpaca\"\n[sampling]\ntemperature = 0.37\ntop_k = 23\ntop_p = 0.85\nmin_p = 0.07\nrepeat_last_n = 42\nrepeat_penalty = 1.2\nmax_tokens = 256\n",
    )
    .unwrap();
    rewind_to_schema_v12(&dir.path().join("data.db"), None);

    let _directory = adamantine_app::data_dir::open_data_dir(dir.path()).unwrap();
    let db = adamantine_app::data_dir::open_plaintext(dir.path())
        .unwrap()
        .database;
    let preset = sampling_presets::for_session(&db, "legacy").unwrap();
    assert_eq!(preset.id, DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(preset.name, "Default");
    assert_eq!(
        preset.params,
        SamplingParams {
            temperature: 0.37,
            top_k: 23,
            top_p: 0.85,
            min_p: 0.07,
            repeat_last_n: 42,
            repeat_penalty: 1.2,
            max_tokens: 256,
        },
    );

    let rewritten = std::fs::read_to_string(config).unwrap();
    assert!(!rewritten.contains("[sampling]"), "{rewritten}");
    assert_eq!(
        rewritten,
        format!("instruct_preset = \"{}\"\n", alpaca_id()),
    );
}

#[test]
fn migrating_an_encrypted_v12_directory_links_sessions_and_keeps_foreign_keys_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let (database, keys) = adamantine_app::data_dir::set_up_passkey(
        dir.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    drop(database);
    rewind_to_schema_v12(&dir.path().join("data.db"), Some(keys.db_key()));
    std::fs::write(
        dir.path().join("config.toml"),
        "[sampling]\ntemperature = 0.37\n",
    )
    .unwrap();

    let (opened, _keys) = adamantine_app::data_dir::unlock_with_keys(dir.path(), keys).unwrap();
    let db = opened.database;

    let preset = sampling_presets::for_session(&db, "legacy").unwrap();
    assert_eq!(preset.id, DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(
        preset.params,
        SamplingParams {
            temperature: 0.37,
            ..SamplingParams::default()
        },
    );
    let missing = uuid::Uuid::new_v4();
    assert!(matches!(
        sampling_presets::set_for_session(&db, "legacy", missing),
        Err(DbError::SamplingPresetNotFound { id }) if id == missing,
    ));
}

#[test]
fn a_stale_config_is_rewritten_without_reseeding_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let _directory = adamantine_app::data_dir::open_data_dir(dir.path()).unwrap();
    let db = adamantine_app::data_dir::set_up_plaintext(dir.path())
        .unwrap()
        .database;
    let edited = SamplingParams {
        temperature: 0.63,
        ..SamplingParams::default()
    };
    sampling_presets::save(
        &db,
        DEFAULT_SAMPLING_PRESET_ID,
        DEFAULT_SAMPLING_PRESET_NAME,
        &edited,
    )
    .unwrap();
    drop(db);

    // A committed migration can leave the old file behind if the rewrite failed.
    std::fs::write(
        &path,
        "# Keep this comment\ninstruct_preset = \"Alpaca\"\n\n[sampling]\ntemperature = 0.37\n",
    )
    .unwrap();
    let db = adamantine_app::data_dir::open_plaintext(dir.path())
        .unwrap()
        .database;

    assert_eq!(
        sampling_presets::get(&db, DEFAULT_SAMPLING_PRESET_ID)
            .unwrap()
            .params,
        edited,
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!(
            "# Keep this comment\ninstruct_preset = \"{}\"\n",
            alpaca_id()
        ),
    );
    assert_eq!(sampling_presets::list(&db).unwrap().len(), 1);
}

fn write_preset_file(dir: &std::path::Path, folder: &str, stem: &str, json: &str) {
    let folder = dir.join("presets").join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{stem}.json")), json).unwrap();
}

fn id_named<T: NamedPreset>(rows: &[Stored<T>], name: &str) -> uuid::Uuid {
    rows.iter()
        .find(|row| row.preset.name() == name)
        .unwrap_or_else(|| panic!("no preset named {name}"))
        .id
}

#[test]
fn upgrading_a_directory_imports_its_preset_files_and_points_the_config_at_them() {
    let dir = tempfile::tempdir().unwrap();
    rewind_to_schema_v12(&dir.path().join("data.db"), None);
    write_preset_file(
        dir.path(),
        "instruct",
        "ChatML",
        r#"{"name":"ChatML","input_sequence":"<edited>"}"#,
    );
    write_preset_file(dir.path(), "instruct", "My Own", r#"{"name":"inner"}"#);
    write_preset_file(
        dir.path(),
        "template",
        "Story",
        r#"{"name":"Story","story_string":"{{description}}"}"#,
    );
    write_preset_file(dir.path(), "reasoning", "Broken", "{ not json");
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        "# Keep this comment\ninstruct_preset = \"mistral\" # and this one\n\
         template_preset = \"story\"\nreasoning_preset = \"OFF\"\n",
    )
    .unwrap();

    let opened = adamantine_app::data_dir::open_database(dir.path(), None).unwrap();

    let broken = dir.path().join("presets/reasoning/Broken.json");
    assert_eq!(opened.rejected_presets.len(), 1);
    assert_eq!(opened.rejected_presets[0].path, broken);
    assert!(broken.exists());
    for imported in [
        "instruct/ChatML.json",
        "instruct/My Own.json",
        "template/Story.json",
    ] {
        assert!(
            !dir.path().join("presets").join(imported).exists(),
            "{imported}"
        );
    }
    for emptied in ["instruct", "template"] {
        assert!(
            !dir.path().join("presets").join(emptied).exists(),
            "{emptied}"
        );
    }

    let db = opened.database;
    let instruct = db.list_instruct_presets().unwrap();
    assert_eq!(instruct.len(), builtin_instruct_presets().len() + 1);
    let chatml = instruct
        .iter()
        .find(|row| row.preset.name == "ChatML")
        .unwrap();
    assert_eq!(chatml.id, id_named(&builtin_instruct_presets(), "ChatML"));
    assert_eq!(chatml.preset.input_sequence, "<edited>");
    let story = id_named(&db.list_context_presets().unwrap(), "Story");
    assert!(!builtin_context_presets().iter().any(|row| row.id == story));
    assert_ne!(id_named(&instruct, "My Own"), id_named(&instruct, "ChatML"));

    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        format!(
            "# Keep this comment\ninstruct_preset = \"{DEFAULT_INSTRUCT_PRESET_ID}\" # and this one\n\
             template_preset = \"{story}\"\nreasoning_preset = \"{OFF_REASONING_PRESET_ID}\"\n"
        ),
    );
}

#[test]
fn preset_names_left_in_the_config_are_rewritten_on_the_next_open() {
    let dir = tempfile::tempdir().unwrap();
    let _directory = adamantine_app::data_dir::open_data_dir(dir.path()).unwrap();
    let db = adamantine_app::data_dir::set_up_plaintext(dir.path())
        .unwrap()
        .database;
    let rows = db.list_reasoning_presets().unwrap();
    drop(db);
    // A committed migration can leave the old file behind if the rewrite failed.
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        "instruct_preset = \"llama2\"\nreasoning_preset = \"deepseek\"\n\
         template_preset = \"Never imported\"\n",
    )
    .unwrap();
    // Only the migration imports files, so one that appears later is left alone.
    write_preset_file(dir.path(), "reasoning", "Later", r#"{"name":"Later"}"#);

    let db = adamantine_app::data_dir::open_plaintext(dir.path())
        .unwrap()
        .database;

    assert_eq!(db.list_reasoning_presets().unwrap(), rows);
    assert!(dir.path().join("presets/reasoning/Later.json").exists());
    let rewritten = format!(
        "instruct_preset = \"{DEFAULT_INSTRUCT_PRESET_ID}\"\n\
         reasoning_preset = \"{DEEPSEEK_REASONING_PRESET_ID}\"\n\
         template_preset = \"Never imported\"\n"
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);

    drop(db);
    drop(adamantine_app::data_dir::open_plaintext(dir.path()).unwrap());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);
}

#[test]
fn a_new_encrypted_directory_imports_the_preset_files_already_in_it() {
    let dir = tempfile::tempdir().unwrap();
    write_preset_file(dir.path(), "reasoning", "Mine", r#"{"name":"Mine"}"#);

    let (db, _keys) = adamantine_app::data_dir::set_up_passkey(
        dir.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();

    id_named(&db.database.list_reasoning_presets().unwrap(), "Mine");
    assert!(!dir.path().join("presets").exists());
}

#[test]
fn the_import_leaves_folders_that_still_hold_something_and_later_opens_leave_empty_ones() {
    let dir = tempfile::tempdir().unwrap();
    write_preset_file(dir.path(), "instruct", "Mine", r#"{"name":"Mine"}"#);
    std::fs::write(dir.path().join("presets/notes.txt"), "kept").unwrap();

    drop(adamantine_app::data_dir::set_up_plaintext(dir.path()).unwrap());

    assert!(!dir.path().join("presets/instruct").exists());
    assert!(dir.path().join("presets/notes.txt").is_file());

    std::fs::create_dir(dir.path().join("presets/instruct")).unwrap();
    drop(adamantine_app::data_dir::open_plaintext(dir.path()).unwrap());

    assert!(dir.path().join("presets/instruct").is_dir());
}

#[cfg(unix)]
#[test]
fn a_config_that_cannot_be_replaced_blocks_neither_the_migration_nor_later_opens() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("data.db");
    rewind_to_schema_v12(&database, None);
    let config = dir.path().join("config.toml");
    let stale = "instruct_preset = \"raw\"\n[sampling]\ntemperature = 0.37\n";
    std::fs::write(&config, stale).unwrap();
    write_preset_file(dir.path(), "instruct", "Mine", r#"{"name":"Mine"}"#);
    let set_mode = |mode| {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // A held connection keeps the WAL sidecars, so the database stays writable while the
    // read-only directory refuses the config's replacement file.
    let sidecar_holder = rusqlite::Connection::open(&database).unwrap();
    sidecar_holder
        .execute_batch("PRAGMA journal_mode = WAL; SELECT * FROM sessions;")
        .unwrap();
    set_mode(0o500);
    // Root, and anyone else who may override file permissions, can still write here.
    if std::fs::write(dir.path().join("write-probe"), "").is_ok() {
        set_mode(0o700);
        eprintln!(
            "skipped: this user can write into a read-only directory, so the config rewrite \
             cannot be made to fail"
        );
        return;
    }

    let opened = [(); 2].map(|()| {
        adamantine_app::data_dir::open_plaintext(dir.path()).map(|opened| {
            sampling_presets::for_session(&opened.database, "legacy")
                .unwrap()
                .params
        })
    });
    set_mode(0o700);

    for params in opened {
        assert_eq!(params.unwrap().temperature, 0.37);
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), stale);
    // The rewrite ran, if without success, so the committed import's files are gone.
    assert!(!dir.path().join("presets/instruct/Mine.json").exists());
    drop(adamantine_app::data_dir::open_plaintext(dir.path()).unwrap());
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        format!("instruct_preset = \"{RAW_INSTRUCT_PRESET_ID}\"\n"),
    );
}

#[test]
fn deleting_a_preset_in_use_moves_its_sessions_to_default() {
    let (_dir, mut db) = database();
    let first = create_session(&mut db).unwrap();
    let second = create_session(&mut db).unwrap();
    let preset =
        sampling_presets::create(&db, "Creative writing", &SamplingParams::default()).unwrap();

    assert_eq!(
        sampling_presets::for_session(&db, &first).unwrap().id,
        DEFAULT_SAMPLING_PRESET_ID
    );
    sampling_presets::set_for_session(&db, &first, preset).unwrap();
    sampling_presets::set_for_session(&db, &second, preset).unwrap();
    assert_eq!(
        sampling_presets::for_session(&db, &first).unwrap().id,
        preset
    );

    assert!(matches!(
        sampling_presets::delete(&mut db, DEFAULT_SAMPLING_PRESET_ID),
        Err(DbError::DeleteDefaultSamplingPreset),
    ));
    assert_eq!(sampling_presets::delete(&mut db, preset).unwrap(), 2);
    assert!(matches!(
        sampling_presets::get(&db, preset),
        Err(DbError::SamplingPresetNotFound { id }) if id == preset,
    ));
    for session in [first, second] {
        assert_eq!(
            sampling_presets::for_session(&db, &session).unwrap().id,
            DEFAULT_SAMPLING_PRESET_ID
        );
    }
}

#[test]
fn renaming_and_duplicating_sampling_presets_preserves_identity_and_values() {
    let (_dir, db) = database();
    let params = SamplingParams {
        top_k: 19,
        ..SamplingParams::default()
    };
    let original = sampling_presets::create(&db, "First name", &params).unwrap();
    sampling_presets::rename(&db, original, "Second name").unwrap();
    let copy = sampling_presets::duplicate(&db, original, "First name").unwrap();

    assert_ne!(copy, original);
    assert_eq!(sampling_presets::get(&db, copy).unwrap().params, params);
    assert_eq!(
        sampling_presets::get(&db, original).unwrap().name,
        "Second name"
    );
    for duplicate_name in [
        sampling_presets::create(&db, "Second name", &params).map(drop),
        sampling_presets::rename(&db, copy, "Second name"),
        sampling_presets::duplicate(&db, original, "Second name").map(drop),
    ] {
        assert!(matches!(
            duplicate_name,
            Err(DbError::SamplingPresetNameInUse { name }) if name == "Second name",
        ));
    }
}

#[test]
fn sampling_resolution_uses_the_link_with_run_only_overrides() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();
    let params = SamplingParams {
        temperature: 0.42,
        top_k: 19,
        ..SamplingParams::default()
    };
    let preset = sampling_presets::create(&db, "Linked", &params).unwrap();
    sampling_presets::set_for_session(&db, &id, preset).unwrap();

    let resolved = sampling_presets::resolve(
        &db,
        Some(&id),
        &SamplingOverrides {
            temperature: Some(0.12),
            ..SamplingOverrides::default()
        },
    )
    .unwrap();

    assert_eq!(resolved.temperature, 0.12);
    assert_eq!(resolved.top_k, 19);
    assert_eq!(sampling_presets::get(&db, preset).unwrap().params, params);
    assert_eq!(
        sampling_presets::resolve(&db, None, &SamplingOverrides::default()).unwrap(),
        SamplingParams::default(),
    );
    let absent = uuid::Uuid::new_v4();
    assert!(matches!(
        sampling_presets::set_for_session(&db, &id, absent),
        Err(DbError::SamplingPresetNotFound { id }) if id == absent,
    ));
    assert_eq!(sampling_presets::for_session(&db, &id).unwrap().id, preset);
}

#[test]
fn a_migrated_group_sessions_action_value_snapshot_is_keyed_by_its_casts_ids() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("data.db");
    drop(Database::open(&db_path, None).unwrap());
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    rewind_schema(&connection, 21).unwrap();
    connection
        .execute_batch(
            "INSERT INTO characters (slug, name, description, personality, scenario, first_mes,
                 mes_example, system_prompt, post_history_instructions, alternate_greetings,
                 created_at, updated_at)
             VALUES
                 ('ada', 'Ada', '', '', '', '', '', '', '', '[]', 'then', 'then'),
                 ('bob', 'Bob', '', '', '', '', '', '', '', '[]', 'then', 'then');
             INSERT INTO sessions (id, created_at, updated_at) VALUES ('group', 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index, action_points)
             VALUES ('group', 'ada', 0, 0.25), ('group', 'bob', 1, 0.75);
             INSERT INTO messages (id, session_id, role, content, timestamp) VALUES
                 (0, 'group', 'user', 'Hello', 'then');
             INSERT INTO messages (id, session_id, parent_id, role, content, timestamp,
                 speaker_slug, pre_turn_action_points)
             VALUES (1, 'group', 0, 'assistant', 'Hi', 'then', 'Ada',
                 '{\"ada\": 0.5, \"Bob\": 0.75}');",
        )
        .unwrap();
    drop(connection);

    let db = adamantine_app::data_dir::open_plaintext(dir.path())
        .unwrap()
        .database;
    let session = open_session(&db, "group").unwrap();

    let [ada, bob] = <[_; 2]>::try_from(session.characters.clone()).unwrap();
    assert_eq!(db.load_character_name(&ada.id).unwrap(), "Ada");
    assert_eq!(db.load_character_name(&bob.id).unwrap(), "Bob");
    let reply = session
        .tree
        .nodes()
        .iter()
        .find(|node| node.message.role == Role::Assistant)
        .unwrap();
    assert_eq!(reply.message.speaker.as_ref(), Some(&ada.id));
    let snapshot: HashMap<CharacterId, f32> =
        serde_json::from_str(reply.message.pre_turn_action_points.as_deref().unwrap()).unwrap();
    assert_eq!(snapshot, HashMap::from([(ada.id, 0.5), (bob.id, 0.75)]));
}
