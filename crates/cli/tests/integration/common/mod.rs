#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::Path;

use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::crypto::DerivedKey;
use adamantine_core::persona::PersonaFile;
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{Message, MessageTree, Role, Session};
use adamantine_core::worldinfo::{Entry, WorldBook};

/// Create a temporary directory for a single test.
///
/// Returns a `TempDir` guard that deletes the directory when dropped.
/// All test I/O should target paths under this directory.
pub fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("failed to create temp dir")
}

/// Derive an encryption key from a fixed test passkey and a fresh salt.
///
/// Writes `root/.salt`. Callers that also need to satisfy the encrypted-mode
/// marker invariant enforced by `validate_data_dir` must create `root/data.db`
/// (typically by opening a `Database` with the returned key).
pub fn test_key(root: &Path) -> DerivedKey {
    let salt_path = root.join(".salt");
    let salt =
        adamantine_core::crypto::load_or_create_salt(&salt_path).expect("failed to create salt");
    adamantine_core::crypto::derive_key("test-passkey", &salt).expect("failed to derive key")
}

/// Build a user message.
pub fn user_msg(content: &str) -> Message {
    Message::new(Role::User, content.to_string())
}

/// Build an assistant message.
pub fn assistant_msg(content: &str) -> Message {
    Message::new(Role::Assistant, content.to_string())
}

/// Build a `Session` with a linear chain of messages (no branching).
///
/// Messages are pushed sequentially so each is a child of the previous.
pub fn linear_session(messages: Vec<Message>) -> Session {
    let mut tree = MessageTree::new();
    for m in messages {
        let parent = tree.head();
        tree.push(parent, m);
    }
    Session {
        tree,
        model: None,
        character: None,
        worldbooks: Vec::new(),
        persona: None,
        scenario: None,
        characters: Vec::new(),
        chat_mode: adamantine_core::group_chat::ChatMode::default(),
        author_note: None,
    }
}

/// Build a minimal `CharacterCard` with only a name and description.
pub fn simple_character(name: &str, description: &str) -> CharacterCard {
    CharacterCard {
        name: name.to_string(),
        description: description.to_string(),
        creator_notes: None,
        personality: String::new(),
        scenario: String::new(),
        first_mes: String::new(),
        mes_example: String::new(),
        system_prompt: String::new(),
        post_history_instructions: String::new(),
        alternate_greetings: Vec::new(),
        author_note: None,
    }
}

/// Build a `WorldBook` with the given name and entries.
pub fn worldbook(name: &str, entries: Vec<Entry>) -> WorldBook {
    WorldBook {
        name: name.to_string(),
        entries,
    }
}

/// Build a single worldbook `Entry` with keyword triggers and content.
pub fn worldbook_entry(keys: Vec<&str>, content: &str) -> Entry {
    Entry {
        title: String::new(),
        keys: keys.into_iter().map(String::from).collect(),
        secondary_keys: Vec::new(),
        selective: false,
        content: content.to_string(),
        constant: false,
        enabled: true,
        order: 0,
        depth: 4,
        case_sensitive: false,
    }
}

/// Write raw JSON to a file for testing import/parse flows.
pub fn write_json_file(path: &Path, json: &str) {
    std::fs::write(path, json).expect("failed to write JSON file");
}

/// Path to the compiled `admc` binary, resolved at compile time by Cargo.
///
/// Spawn it with `.output()`, not `.status()`, so a failing assertion can print its stderr.
pub fn client_bin() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_admc"))
}

/// Writes an executable `/bin/sh` script named `name` that runs `body` into `dir` and returns
/// its path.
///
/// A child process does the writing. Were this process to hold a writable descriptor to the
/// script, a test forking on another thread would inherit it, and executing the script would
/// fail with "Text file busy" until that fork had run its own program.
#[cfg(unix)]
pub fn executable_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    let output = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '#!/bin/sh\n%s\n' "$2" > "$1" && chmod 755 "$1""#,
            "sh",
        ])
        .arg(&path)
        .arg(body)
        .output()
        .expect("failed to run the script writer");
    assert!(
        output.status.success(),
        "could not write {}: {output:?}",
        path.display()
    );
    path
}

/// [`executable_script`] named `askpass`, for use as `ADAMANTINE_ASKPASS`.
#[cfg(unix)]
pub fn askpass_script(dir: &Path, body: &str) -> std::path::PathBuf {
    executable_script(dir, "askpass", body)
}

/// Copies the executable `source` to `destination`, from a child process for the reason
/// [`executable_script`] gives.
#[cfg(unix)]
pub fn copy_executable(source: &Path, destination: &Path) {
    let output = std::process::Command::new("cp")
        .arg(source)
        .arg(destination)
        .output()
        .expect("failed to run cp");
    assert!(
        output.status.success(),
        "could not copy {} to {}: {output:?}",
        source.display(),
        destination.display()
    );
}

/// Seed a fresh plain-text database with the given (display_name, role, content) rows.
///
/// Opens `Database` first to run migrations, drops it, then inserts rows via a raw
/// `rusqlite::Connection` (which is callable from outside the `adamantine-cli` crate).
/// Returns the `TempDir` guard; callers must keep it alive for the duration of the test.
pub fn seed_search_db(rows: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let dir = temp_dir();
    let db_path = dir.path().join("data.db");
    {
        let _db = adamantine_storage::db::Database::open(&db_path, None).expect("open plain db");
    }
    let conn = rusqlite::Connection::open(&db_path).expect("open conn");
    let mut session_ids: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    for (display, role, content) in rows {
        let session_id = format!("sess-{display}");
        let display_owned = (*display).to_owned();
        if !session_ids.contains_key(&display_owned) {
            conn.execute(
                "INSERT INTO sessions (id, display_name, created_at, updated_at) \
                 VALUES (?1, ?2, 'now', 'now')",
                rusqlite::params![session_id, display],
            )
            .expect("insert session");
            session_ids.insert(display_owned.clone(), 0);
        }
        let next_id = session_ids.get_mut(&display_owned).unwrap();
        conn.execute(
            "INSERT INTO messages \
             (id, session_id, parent_id, preferred_child_id, role, content, timestamp) \
             VALUES (?1, ?2, NULL, NULL, ?3, ?4, '2026-01-01T00:00:00Z')",
            rusqlite::params![*next_id, session_id, role, content],
        )
        .expect("insert message");
        *next_id += 1;
    }
    dir
}

/// Opens (and migrates) a plaintext database at `db_path` and inserts one persona named
/// `alice`, so subcommand tests have a row to dump, restore, or list. Returns its id.
pub fn seed_persona_db(db_path: &Path) -> PersonaId {
    let db = adamantine_storage::db::Database::open(db_path, None).expect("open plain db");
    db.insert_persona(&PersonaFile {
        name: "alice".to_owned(),
        persona: "curious".to_owned(),
    })
    .expect("insert alice")
}

/// The id of the live card in `db` named `name` in any case.
pub fn character_named(db: &adamantine_storage::db::Database, name: &str) -> CharacterId {
    db.find_character(name)
        .unwrap()
        .unwrap_or_else(|| panic!("no character is named {name:?}"))
        .0
}

/// The id of the persona in `db` named `name` in any case.
pub fn persona_named(db: &adamantine_storage::db::Database, name: &str) -> PersonaId {
    db.find_persona(name)
        .unwrap()
        .unwrap_or_else(|| panic!("no persona is named {name:?}"))
        .0
}

/// Import a character card (minimal JSON) into `data_dir` using the CLI binary.
///
/// Creates a temporary JSON file named `{stem}.json` whose card is named `name`, spawns the
/// `import` subcommand, and asserts that it succeeds.
pub fn import_card(data_dir: &std::path::Path, stem: &str, name: &str) {
    let tmp = temp_dir();
    let card_path = tmp.path().join(format!("{stem}.json"));
    let json = format!(
        r#"{{"name":"{name}","description":"","personality":"","scenario":"","first_mes":"","mes_example":""}}"#
    );
    std::fs::write(&card_path, json).unwrap();
    let out = std::process::Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            card_path.to_str().unwrap(),
        ])
        .output()
        .expect("failed to spawn import");
    assert!(
        out.status.success(),
        "import {stem} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Import a persona (plain-text file) into `data_dir` using the CLI binary.
///
/// Creates a temporary `.txt` file named `{name}.txt`, spawns `import --type persona`, and
/// asserts success, which stores a persona named `name`. The persona text is minimal; only the
/// name matters for CLI validation tests.
pub fn import_persona(data_dir: &std::path::Path, name: &str) {
    let tmp = temp_dir();
    let persona_path = tmp.path().join(format!("{name}.txt"));
    std::fs::write(&persona_path, format!("Name: {name}\nA test persona.\n")).unwrap();
    let out = std::process::Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            "--type",
            "persona",
            persona_path.to_str().unwrap(),
        ])
        .output()
        .expect("failed to spawn import persona");
    assert!(
        out.status.success(),
        "import persona {name} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
