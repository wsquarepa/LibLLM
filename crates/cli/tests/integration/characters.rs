//! Character cards and Personas keyed by UUID (ADR-0018), through the `admc` contract: name
//! lookup at the input boundaries, renaming in place, and the migration from slug keys.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::process::Output;

use adamantine_app::sessions_store::{self, NewChat};
#[cfg(unix)]
use adamantine_core::character::CHARACTER_KIND;
#[cfg(unix)]
use adamantine_core::identity::migrated_id;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_storage::db::Database;
#[cfg(unix)]
use adamantine_storage::db::migrations::rewind::rewind_schema;

use crate::common;

fn plaintext_run(data: &Path) -> Command {
    let mut command = Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data)
        .arg("--no-encrypt")
        .env_remove("ADAMANTINE_PASSKEY");
    command
}

#[cfg(unix)]
fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs `admc edit character <name>` with `$EDITOR` running `script` on the file, whose path is
/// `$1`.
#[cfg(unix)]
fn edit_character(data: &Path, name: &str, script: &str) -> Output {
    let scripts = common::temp_dir();
    let editor = common::executable_script(scripts.path(), "editor", script);
    plaintext_run(data)
        .args(["edit", "character", name])
        .env("EDITOR", editor)
        .output()
        .unwrap()
}

/// Stores a one-character chat with the only stored card and returns its id.
fn chat_with_the_only_card(data: &Path) -> String {
    let mut db = Database::open(&data.join("data.db"), None).unwrap();
    let [(character, _)] = <[_; 1]>::try_from(db.list_characters().unwrap()).unwrap();
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &character,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap()
}

/// The name on the card the session `id` is linked to.
#[cfg(unix)]
fn linked_card_name(data: &Path, id: &str) -> String {
    let db = Database::open(&data.join("data.db"), None).unwrap();
    let session = db.load_session(id).unwrap();
    db.load_character(session.character.as_ref().unwrap())
        .unwrap()
        .name
}

#[cfg(unix)]
#[test]
fn renaming_a_card_with_admc_edit_keeps_its_sessions_linked() {
    let data = common::temp_dir();
    common::import_card(data.path(), "ada", "Ada");
    let session = chat_with_the_only_card(data.path());

    let edited = edit_character(
        data.path(),
        "ADA",
        r#"sed 's/"Ada"/"Ada Lovelace"/' "$1" > "$1.tmp" && mv "$1.tmp" "$1""#,
    );

    assert_success(&edited);
    assert_eq!(linked_card_name(data.path(), &session), "Ada Lovelace");
}

#[cfg(unix)]
#[test]
fn a_rename_onto_a_taken_name_is_refused_naming_that_card_and_changes_neither() {
    let data = common::temp_dir();
    common::import_card(data.path(), "ada", "Ada");
    common::import_card(data.path(), "bob", "Bob");

    let edited = edit_character(
        data.path(),
        "ada",
        r#"sed 's/"Ada"/"BOB"/' "$1" > "$1.tmp" && mv "$1.tmp" "$1""#,
    );

    assert!(!edited.status.success());
    let stderr = String::from_utf8_lossy(&edited.stderr);
    assert!(stderr.contains("\"Bob\""), "stderr: {stderr}");
    let db = Database::open(&data.path().join("data.db"), None).unwrap();
    let names: Vec<String> = db
        .list_characters()
        .unwrap()
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    assert_eq!(names, ["Ada", "Bob"]);
}

#[test]
fn continuing_a_chat_whose_character_was_deleted_is_refused_naming_it() {
    let data = common::temp_dir();
    common::import_card(data.path(), "ada", "Ada");
    let session = chat_with_the_only_card(data.path());
    let mut db = Database::open(&data.path().join("data.db"), None).unwrap();
    let ada = common::character_named(&db, "Ada");
    db.delete_character(&ada).unwrap();
    drop(db);

    let output = plaintext_run(data.path())
        .args(["--continue", &session, "-m", "Are you there?"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "this chat's character \"Ada\" was deleted; pass another card with -c/--character \
             and -p/--persona to continue it as a new session"
        ),
        "stderr: {stderr}"
    );
    let db = Database::open(&data.path().join("data.db"), None).unwrap();
    assert_eq!(db.load_session(&session).unwrap().tree.node_count(), 0);
}

/// Seeds `data` as a 4.0 directory left it: cards, a persona and sessions keyed by slug, with
/// sessions that reference a card that is gone, one that references a card by its name, a group
/// with history whose every card is gone, and `config.toml` naming the persona's slug.
#[cfg(unix)]
fn seed_slug_keyed_directory(data: &Path) {
    let db_path = data.join("data.db");
    drop(Database::open(&db_path, None).unwrap());
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    rewind_schema(&connection, 21).unwrap();
    connection
        .execute_batch(
            "INSERT INTO characters (slug, name, description, personality, scenario, first_mes,
                 mes_example, system_prompt, post_history_instructions, alternate_greetings,
                 created_at, updated_at)
             VALUES
                 ('ada-lovelace', 'Ada Lovelace', '', '', '', '', '', '', '', '[]', 'then', 'then'),
                 ('bob', 'Bob', '', '', '', '', '', '', '', '[]', 'then', 'then');
             INSERT INTO personas (slug, name, persona, created_at, updated_at) VALUES
                 ('charles', 'Charles', 'An inventor.', 'then', 'then');
             INSERT INTO sessions (id, character, persona, head_id, created_at, updated_at)
             VALUES
                 ('solo', 'ada-lovelace', 'charles', NULL, 'then', 'then'),
                 ('by-name', 'Ada Lovelace', NULL, NULL, 'then', 'then'),
                 ('orphan', 'Gone Away', NULL, NULL, 'then', 'then'),
                 ('group', NULL, NULL, NULL, 'then', 'then'),
                 ('pair', NULL, NULL, NULL, 'then', 'then'),
                 ('lost', NULL, NULL, 1, 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('solo', 'ada-lovelace', 0),
                 ('group', 'ada-lovelace', 0), ('group', 'Gone Away', 1), ('group', 'bob', 2),
                 ('pair', 'Gone Away', 0), ('pair', 'Bob', 1),
                 ('lost', 'Long Gone', 0), ('lost', 'Never Was', 1);
             INSERT INTO messages (id, session_id, parent_id, role, content, timestamp,
                 speaker_slug)
             VALUES
                 (0, 'lost', NULL, 'user', 'Hello, both.', 'then', NULL),
                 (1, 'lost', 0, 'assistant', 'Hello.', 'then', 'Long Gone');",
        )
        .unwrap();
    std::fs::write(data.join("config.toml"), "default_persona = \"charles\"\n").unwrap();
}

/// Each card's id and name, live or deleted, ordered by name.
#[cfg(unix)]
fn stored_characters(data: &Path) -> Vec<(String, String)> {
    let connection = rusqlite::Connection::open(data.join("data.db")).unwrap();
    let mut statement = connection
        .prepare("SELECT id, name FROM characters ORDER BY name")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn a_slug_keyed_directory_migrates_to_stable_uuids_with_its_links_and_config_intact() {
    let [first, second] = [common::temp_dir(), common::temp_dir()];
    for data in [&first, &second] {
        seed_slug_keyed_directory(data.path());
        assert_success(&edit_character(data.path(), "ADA LOVELACE", "true"));
    }

    let characters = stored_characters(first.path());
    assert_eq!(characters, stored_characters(second.path()));
    assert_eq!(
        characters,
        [
            (
                migrated_id(CHARACTER_KIND, "ada-lovelace").to_string(),
                "Ada Lovelace".to_owned()
            ),
            (
                migrated_id(CHARACTER_KIND, "bob").to_string(),
                "Bob".to_owned()
            ),
            (
                migrated_id(CHARACTER_KIND, "Gone Away").to_string(),
                "Gone Away".to_owned()
            ),
            (
                migrated_id(CHARACTER_KIND, "Long Gone").to_string(),
                "Long Gone".to_owned()
            ),
            (
                migrated_id(CHARACTER_KIND, "Never Was").to_string(),
                "Never Was".to_owned()
            ),
        ]
    );
    let db = Database::open(&first.path().join("data.db"), None).unwrap();
    let ada = common::character_named(&db, "ada lovelace");
    let bob = common::character_named(&db, "BOB");
    let charles = common::persona_named(&db, "charles");
    assert_eq!(
        db.find_character("Gone Away").unwrap(),
        None,
        "a deleted character is never found by name"
    );
    let solo = db.load_session("solo").unwrap();
    assert_eq!(solo.character.as_ref(), Some(&ada));
    assert_eq!(solo.persona.as_ref(), Some(&charles));
    assert_eq!(
        db.load_session("by-name").unwrap().character.as_ref(),
        Some(&ada),
        "a card's name in the legacy column links that card"
    );
    let orphan = db.load_session("orphan").unwrap();
    assert_eq!(
        db.load_character_name(orphan.character.as_ref().unwrap())
            .unwrap(),
        "Gone Away"
    );
    let group = db.load_session("group").unwrap();
    assert_eq!(
        group
            .characters
            .iter()
            .map(|member| member.id.clone())
            .collect::<Vec<_>>(),
        [ada, bob.clone()]
    );
    let pair = db.load_session("pair").unwrap();
    assert_eq!(pair.character, Some(bob));
    assert!(!pair.is_group());
    let lost = db.load_session("lost").unwrap();
    assert_eq!(
        lost.characters
            .iter()
            .map(|member| member.id.to_string())
            .collect::<Vec<_>>(),
        [
            migrated_id(CHARACTER_KIND, "Long Gone").to_string(),
            migrated_id(CHARACTER_KIND, "Never Was").to_string(),
        ],
        "a group whose every card is gone keeps its deleted members"
    );
    assert_eq!(lost.tree.node_count(), 2);
    assert_eq!(
        std::fs::read_to_string(first.path().join("config.toml")).unwrap(),
        format!("default_persona = \"{charles}\"\n")
    );
    drop(db);

    let output = plaintext_run(first.path())
        .args(["--continue", "lost", "-m", "Is anyone there?"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pass another card with -c/--character and -p/--persona to continue it"),
        "stderr: {stderr}"
    );
    let db = Database::open(&first.path().join("data.db"), None).unwrap();
    assert_eq!(db.load_session("lost").unwrap().tree.node_count(), 2);
}
