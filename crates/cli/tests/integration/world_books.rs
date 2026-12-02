//! Subprocess tests for World books keyed by UUID: the migration of a 3.x data directory, the
//! config rewrite that follows it, the turn prompt's book loading, `admc edit worldbook` and
//! `admc import` of a World book.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use crate::common;

use std::path::Path;
use std::process::{Command, Output};

use adamantine_core::session::{Message, Role, Session};
use adamantine_core::worldinfo::WorldBook;
use adamantine_storage::db::Database;
use common::client_bin;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SESSION: &str = "existing";
const MIDDLE_EARTH_LORE: &str = "The Shire lies in the north-west.";
/// UUIDv5 of `worldbook:middle-earth` in ADR-0018's namespace, computed outside this codebase.
const MIDDLE_EARTH_ID: &str = "317b8b02-4bc4-5788-86d5-a0acff4a2bc3";

/// What 3.x left on disk: World books keyed by slug, and session attachments holding whatever
/// name the attaching code stored, which was not always the slug.
const SCHEMA_3X_WORLD_BOOKS: &str = "
    DELETE FROM schema_version WHERE version > 17;
    DROP TABLE session_worldbooks;
    DROP TABLE worldbooks;
    CREATE TABLE worldbooks (
        slug TEXT PRIMARY KEY NOT NULL,
        name TEXT NOT NULL,
        entries TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE session_worldbooks (
        session_id TEXT NOT NULL,
        worldbook_slug TEXT NOT NULL,
        PRIMARY KEY (session_id, worldbook_slug),
        FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
    );";

/// Stores, in the current schema, a session `SESSION` led by a character and attaching the World
/// books `attached`.
fn seed_session(db: &mut Database, attached: Vec<Uuid>) {
    db.insert_character("guide", &common::simple_character("Guide", ""))
        .unwrap();
    let mut session = Session {
        character: Some("guide".to_owned()),
        worldbooks: attached,
        ..Session::default()
    };
    session
        .tree
        .push(None, Message::new(Role::Assistant, "Welcome.".to_owned()));
    db.insert_session(SESSION, &session).unwrap();
}

fn middle_earth() -> WorldBook {
    common::worldbook(
        "Middle Earth",
        vec![common::worldbook_entry(vec!["shire"], MIDDLE_EARTH_LORE)],
    )
}

/// Seeds `data` as a 3.x directory would be: a session led by a character, the World book
/// "Middle Earth" stored under the slug `middle-earth`, and the session attachments `attached`
/// as 3.x stored them.
fn seed_3x_directory(data: &Path, attached: &[&str]) {
    let db_path = data.join("data.db");
    seed_session(&mut Database::open(&db_path, None).unwrap(), Vec::new());

    let entries = serde_json::to_string(&middle_earth().entries).unwrap();
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    connection.execute_batch(SCHEMA_3X_WORLD_BOOKS).unwrap();
    connection
        .execute(
            "INSERT INTO worldbooks (slug, name, entries, created_at, updated_at)
             VALUES ('middle-earth', 'Middle Earth', ?1, 'then', 'then')",
            [entries],
        )
        .unwrap();
    for name in attached {
        connection
            .execute(
                "INSERT INTO session_worldbooks (session_id, worldbook_slug) VALUES (?1, ?2)",
                [SESSION, name],
            )
            .unwrap();
    }
}

fn plaintext_run(data: &Path) -> Command {
    let mut command = Command::new(client_bin());
    command
        .arg("-d")
        .arg(data)
        .arg("--no-encrypt")
        .env_remove("ADAMANTINE_PASSKEY");
    command
}

/// Continues the seeded session with "tell me of the shire" against a mock server, writing the
/// debug log to `log`. Returns the run's output and the prompt the server received.
async fn continue_session(data: &Path, log: &Path) -> (Output, String) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;
    let mut command = plaintext_run(data);
    command
        .arg("--debug")
        .arg(log)
        .args(["--continue", SESSION, "--api-url", &server.uri()])
        .args(["-m", "tell me of the shire"])
        .stdin(std::process::Stdio::null());
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.unwrap();
    let request = requests
        .iter()
        .find(|request| request.url.path() == "/completions")
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    (output, body["prompt"].as_str().unwrap().to_owned())
}

/// The lines of the debug log at `log` that carry `event`.
fn log_lines(log: &Path, event: &str) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .filter(|line| line.contains(event))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn a_migrated_attachment_named_unlike_its_slug_injects_and_an_unknown_one_is_dropped() {
    let dir = common::temp_dir();
    seed_3x_directory(dir.path(), &["Middle Earth", "Lost Tales"]);
    let log = dir.path().join("debug.log");

    let (_, prompt) = continue_session(dir.path(), &log).await;

    assert!(prompt.contains(MIDDLE_EARTH_LORE), "{prompt}");
    let dropped = log_lines(&log, "worldbook_migration.attachments_dropped");
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(
        dropped[0].contains("WARN") && dropped[0].contains("dropped=1"),
        "{dropped:?}"
    );
}

const GLOBAL_NAMES: &str = "# globals\nworldbooks = [\"Middle Earth\", \"Lost Tales\"] # kept\n";

#[tokio::test]
async fn the_config_names_become_uuids_on_the_first_start_and_a_failed_rewrite_is_repaired() {
    let dir = common::temp_dir();
    seed_3x_directory(dir.path(), &[]);
    let config = dir.path().join("config.toml");
    std::fs::write(&config, GLOBAL_NAMES).unwrap();
    let log = dir.path().join("debug.log");
    let rewritten = format!("# globals\nworldbooks = [\"{MIDDLE_EARTH_ID}\"] # kept\n");

    let (_, prompt) = continue_session(dir.path(), &log).await;

    assert!(prompt.contains(MIDDLE_EARTH_LORE), "{prompt}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);
    let dropped = log_lines(&log, "worldbook_migration.global_names_dropped");
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(
        dropped[0].contains("WARN") && dropped[0].contains("dropped=1"),
        "{dropped:?}"
    );

    // A rewrite that failed after the migration committed leaves the names in place.
    std::fs::write(&config, GLOBAL_NAMES).unwrap();
    let (_, prompt) = continue_session(dir.path(), &log).await;
    assert!(prompt.contains(MIDDLE_EARTH_LORE), "{prompt}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);

    let modified = std::fs::metadata(&config).unwrap().modified().unwrap();
    continue_session(dir.path(), &log).await;
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);
    assert_eq!(
        std::fs::metadata(&config).unwrap().modified().unwrap(),
        modified
    );
}

#[tokio::test]
async fn restoring_a_3x_database_migrates_its_books_to_the_uuids_the_config_holds() {
    let dir = common::temp_dir();
    seed_3x_directory(dir.path(), &[]);
    let config = dir.path().join("config.toml");
    std::fs::write(&config, GLOBAL_NAMES).unwrap();
    let log = dir.path().join("debug.log");
    continue_session(dir.path(), &log).await;
    let rewritten = std::fs::read_to_string(&config).unwrap();

    for file in ["data.db", "data.db-wal", "data.db-shm"] {
        let path = dir.path().join(file);
        if path.exists() {
            std::fs::remove_file(path).unwrap();
        }
    }
    seed_3x_directory(dir.path(), &[]);
    let (_, prompt) = continue_session(dir.path(), &log).await;

    assert!(prompt.contains(MIDDLE_EARTH_LORE), "{prompt}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);
}

#[tokio::test]
async fn a_global_uuid_with_no_book_is_skipped_with_a_warning_and_the_turn_still_sends() {
    let dir = common::temp_dir();
    let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
    let book = db.insert_worldbook(&middle_earth()).unwrap();
    seed_session(&mut db, vec![book]);
    drop(db);
    let missing = Uuid::new_v4();
    std::fs::write(
        dir.path().join("config.toml"),
        format!("worldbooks = [\"{missing}\"]\n"),
    )
    .unwrap();
    let log = dir.path().join("debug.log");

    let (_, prompt) = continue_session(dir.path(), &log).await;

    assert!(prompt.contains(MIDDLE_EARTH_LORE), "{prompt}");
    let skipped = log_lines(&log, "worldbook.missing");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("WARN") && skipped[0].contains(&missing.to_string()),
        "{skipped:?}"
    );
}

/// Runs `admc edit worldbook <name>` with `$EDITOR` running `script` on the file, with the file's
/// path as `$1` and `capture` as `$CAPTURE`.
fn edit_worldbook(data: &Path, name: &str, script: &str, capture: &Path) -> Output {
    let scripts = common::temp_dir();
    let editor = common::executable_script(scripts.path(), "editor", script);
    plaintext_run(data)
        .args(["edit", "worldbook", name])
        .env("EDITOR", editor)
        .env("CAPTURE", capture)
        .output()
        .unwrap()
}

/// The JSON `admc edit worldbook <name>` hands the editor, which saves it unchanged.
fn edited_json(data: &Path, name: &str) -> serde_json::Value {
    let capture = data.join("captured.json");
    let output = edit_worldbook(data, name, r#"cp "$1" "$CAPTURE""#, &capture);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&std::fs::read_to_string(capture).unwrap()).unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn editing_a_book_found_in_any_capitalisation_renames_it_under_the_same_uuid() {
    let dir = common::temp_dir();
    let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
    let book = db.insert_worldbook(&middle_earth()).unwrap();
    seed_session(&mut db, vec![book]);
    drop(db);

    let output = edit_worldbook(
        dir.path(),
        "MIDDLE earth",
        r#"sed 's/"Middle Earth"/"Arda"/' "$1" > "$1.tmp" && mv "$1.tmp" "$1""#,
        &dir.path().join("unused"),
    );

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = edited_json(dir.path(), "arda");
    assert_eq!(json["name"], "Arda");
    assert!(json.get("id").is_none(), "{json}");
    let (_, prompt) = continue_session(dir.path(), &dir.path().join("debug.log")).await;
    assert!(prompt.contains(MIDDLE_EARTH_LORE), "{prompt}");
}

#[cfg(unix)]
#[test]
fn a_rename_onto_a_taken_name_is_refused_and_leaves_both_books_unchanged() {
    let dir = common::temp_dir();
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    db.insert_worldbook(&middle_earth()).unwrap();
    db.insert_worldbook(&common::worldbook("Arda", Vec::new()))
        .unwrap();
    drop(db);
    let before = (
        edited_json(dir.path(), "Middle Earth"),
        edited_json(dir.path(), "Arda"),
    );

    let output = edit_worldbook(
        dir.path(),
        "middle earth",
        r#"sed 's/"Middle Earth"/"ARDA"/' "$1" > "$1.tmp" && mv "$1.tmp" "$1""#,
        &dir.path().join("unused"),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains("a world book named \"ARDA\" already exists"),
        "stderr: {stderr}"
    );
    let after = (
        edited_json(dir.path(), "Middle Earth"),
        edited_json(dir.path(), "Arda"),
    );
    assert_eq!(after, before);
}

fn import(data: &Path, file: &Path) -> Output {
    plaintext_run(data)
        .arg("import")
        .arg(file)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn importing_a_book_whose_name_is_taken_in_another_case_fails() {
    let dir = common::temp_dir();
    let data = dir.path().join("data");
    let first = dir.path().join("first.json");
    let second = dir.path().join("second.json");
    std::fs::write(
        &first,
        r#"{"name": "Lore", "entries": {"0": {"key": ["k"], "content": "first"}}}"#,
    )
    .unwrap();
    std::fs::write(
        &second,
        r#"{"name": "LORE", "entries": {"0": {"key": ["k"], "content": "second"}}}"#,
    )
    .unwrap();

    let stored = import(&data, &first);
    let refused = import(&data, &second);

    assert!(
        stored.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&stored.stderr)
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains("a World book named \"Lore\" already exists"),
        "stderr: {stderr}"
    );
    let json = edited_json(&data, "lore");
    assert_eq!(json["name"], "Lore");
    assert_eq!(json["entries"][0]["content"], "first");
}
