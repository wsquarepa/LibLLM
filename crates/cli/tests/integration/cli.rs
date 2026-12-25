use crate::common;

use std::io::Write as _;

use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::NewChat;
use adamantine_cli::cli::{Args, Command};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::regex_rules::{RegexRule, Scope, Target};
use adamantine_core::sampling::{
    DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME, SamplingParams,
};
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::system_prompt::ASSISTANT_SYSTEM_PROMPT_ID;
#[cfg(unix)]
use adamantine_core::system_prompt::ROLEPLAY_SYSTEM_PROMPT_ID;
use adamantine_storage::db::Database;
use adamantine_storage::db::migrations::rewind::rewind_schema;
use clap::Parser;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn cli_without_action_prints_help_and_exits_zero() {
    let data_dir = tempfile::tempdir().expect("data-dir");
    let output = std::process::Command::new(common::client_bin())
        .arg("--data")
        .arg(data_dir.path())
        .output()
        .expect("spawn client");

    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("help is UTF-8");
    assert!(stdout.contains("Usage: admc"), "stdout: {stdout}");
    assert!(stdout.contains("Commands:"), "stdout: {stdout}");
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_dir(data_dir.path()).unwrap().count(), 0);
}

#[test]
fn no_summarize_is_a_visible_flag_that_sets_the_override() {
    let with_flag = Args::try_parse_from(["admc", "--no-summarize", "-m", "hello"]).unwrap();
    let without = Args::try_parse_from(["admc", "-m", "hello"]).unwrap();

    assert!(with_flag.cli_overrides().no_summarize);
    assert!(!without.cli_overrides().no_summarize);
    let help = <Args as clap::CommandFactory>::command()
        .render_long_help()
        .to_string();
    assert!(help.contains("--no-summarize"), "{help}");
}

#[test]
fn parse_sampling_overrides() {
    let args = Args::try_parse_from(["admc", "--temperature", "0.5", "--top-k", "10"]).unwrap();
    let overrides = args.sampling_overrides();
    assert_eq!(overrides.temperature, Some(0.5));
    assert_eq!(overrides.top_k, Some(10));
}

#[test]
fn parse_edit_subcommand() {
    let args = Args::try_parse_from(["admc", "edit", "character", "my_char"]).unwrap();
    match args.command {
        Some(Command::Edit { kind, name }) => {
            assert_eq!(kind, "character");
            assert_eq!(name, "my_char");
        }
        _ => panic!("expected Command::Edit"),
    }
}

#[cfg(unix)]
#[test]
fn editing_a_character_name_keeps_its_id_and_its_picture() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    let db = adamantine_storage::db::Database::open(&db_path, None).unwrap();
    let ada_id = db
        .insert_character(&common::simple_character("Ada", "A mathematician."))
        .unwrap();
    db.set_character_picture(&ada_id, include_bytes!("../fixtures/ada-card.png"))
        .unwrap();
    let original = db.load_character_picture(&ada_id).unwrap().unwrap();
    drop(db);

    let editor = common::executable_script(
        dir.path(),
        "editor",
        r#"sed 's/"Ada"/"Ada Lovelace"/' "$1" > "$1.tmp" && mv "$1.tmp" "$1""#,
    );
    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--no-encrypt", "edit", "character", "ada"])
        .env("EDITOR", &editor)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = adamantine_storage::db::Database::open(&db_path, None).unwrap();
    assert_eq!(
        db.list_characters().unwrap(),
        [(ada_id.clone(), "Ada Lovelace".to_owned())]
    );
    assert_eq!(db.load_character_picture(&ada_id).unwrap(), Some(original));
}

#[test]
fn parse_import_with_type() {
    let args = Args::try_parse_from(["admc", "import", "-t", "persona", "note.txt"]).unwrap();
    match args.command {
        Some(Command::Import { kind, .. }) => {
            assert_eq!(kind, Some("persona".to_string()));
        }
        _ => panic!("expected Command::Import"),
    }
}

#[test]
fn parse_no_encrypt_without_data_errors() {
    let result = Args::try_parse_from(["admc", "--no-encrypt"]);
    assert!(
        result.is_err(),
        "--no-encrypt without -d should be rejected"
    );
}

#[test]
fn explicit_passkey_without_data_is_rejected() {
    let output = std::process::Command::new(common::client_bin())
        .args(["--passkey", "secret", "-m", "hi"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("the following required arguments were not provided:\n  --data <DATA>"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn environment_passkey_does_not_prevent_an_ephemeral_message() {
    let home = common::temp_dir();
    let mut command = default_directory_run(home.path());
    command.env("ADAMANTINE_PASSKEY", "secret");

    let (stderr, _) = send_one_message(command).await;

    assert!(!stderr.contains("Session:"), "{stderr}");
    let data_dir = home.path().join(adamantine_config::DATA_DIR_NAME);
    assert!(!data_dir.join("data.db").exists());
    assert!(!data_dir.join(".salt").exists());
}

#[test]
fn parse_continue_without_data_errors() {
    let result = Args::try_parse_from(["admc", "--continue", "uuid"]);
    assert!(result.is_err(), "--continue without -d should be rejected");
}

#[test]
fn parse_continue_without_message_errors() {
    let result = Args::try_parse_from(["admc", "-d", "./data", "--continue", "uuid"]);
    assert!(result.is_err(), "--continue without -m should be rejected");
}

#[test]
fn parse_update_without_branch() {
    let args = Args::try_parse_from(["admc", "update"]).unwrap();
    match args.command {
        Some(Command::Update { branch, yes }) => {
            assert!(branch.is_none());
            assert!(!yes);
        }
        _ => panic!("expected Command::Update"),
    }
}

#[test]
fn parse_update_with_branch() {
    let args = Args::try_parse_from(["admc", "update", "feat/foo"]).unwrap();
    match args.command {
        Some(Command::Update { branch, .. }) => assert_eq!(branch.as_deref(), Some("feat/foo")),
        _ => panic!("expected Command::Update"),
    }
}

#[test]
fn cli_overrides_persona_keeps_the_name_as_typed() {
    let args = Args::try_parse_from(["admc", "-c", "Example", "-p", "Alice Cooper"]).unwrap();
    let overrides = args.cli_overrides();
    assert_eq!(overrides.persona.as_deref(), Some("Alice Cooper"));
}

#[test]
fn parse_auth_type_accepts_all_variants() {
    for (flag, expected) in [
        ("none", adamantine_cli::cli::AuthKindArg::None),
        ("basic", adamantine_cli::cli::AuthKindArg::Basic),
        ("bearer", adamantine_cli::cli::AuthKindArg::Bearer),
        ("header", adamantine_cli::cli::AuthKindArg::Header),
        ("query", adamantine_cli::cli::AuthKindArg::Query),
    ] {
        let args = Args::try_parse_from(["admc", "--auth-type", flag]).unwrap();
        assert_eq!(args.auth_type, Some(expected));
    }
}

#[test]
fn every_connection_flag_reaches_its_setting() {
    let flags = Args::try_parse_from([
        "admc",
        "--api-url",
        "http://example.com/v1",
        "--tls-skip-verify",
        "--auth-type",
        "header",
        "--auth-basic-username",
        "alice",
        "--auth-header-name",
        "X-Api-Key",
        "--auth-query-name",
        "api_key",
    ])
    .unwrap()
    .connection_flags();
    assert_eq!(flags.api_url.as_deref(), Some("http://example.com/v1"));
    assert!(flags.tls_skip_verify);
    assert_eq!(
        flags.auth_type,
        Some(adamantine_core::config::AuthKind::Header)
    );
    assert_eq!(flags.auth_basic_username.as_deref(), Some("alice"));
    assert_eq!(flags.auth_header_name.as_deref(), Some("X-Api-Key"));
    assert_eq!(flags.auth_query_name.as_deref(), Some("api_key"));
}

#[test]
fn cli_legacy_dir_without_encryption_flag_exits_nonzero() {
    let data_dir = tempfile::tempdir().expect("data-dir");
    let sessions_dir = data_dir.path().join("sessions");
    std::fs::create_dir(&sessions_dir).expect("create sessions dir");
    std::fs::write(sessions_dir.join("session.json"), "{}").expect("write legacy session");

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(data_dir.path())
        .arg("-m")
        .arg("hello")
        .output()
        .expect("spawn client");

    assert!(
        !output.status.success(),
        "expected non-zero exit when legacy data is present without --no-encrypt/--passkey; stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--no-encrypt") && stderr.contains("--passkey"),
        "expected error to ask for --no-encrypt or --passkey, got: {stderr}"
    );
}

#[test]
fn search_text_output_lists_hits() {
    let dir = common::seed_search_db(&[
        ("alpha", "user", "remember to redact PII before sending"),
        ("alpha", "assistant", "redaction working now"),
        ("beta", "user", "unrelated message"),
    ]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .arg("search")
        .arg("redact")
        .output()
        .expect("client search did not run");

    assert!(
        output.status.success(),
        "exit status: {} stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("[alpha"), "missing hit header: {stdout}");
    assert!(stdout.contains("redact"));
    assert!(stdout.contains("2 hits."));
}

#[test]
fn search_punctuated_words_match_indexed_text() {
    let dir = common::seed_search_db(&[
        ("alpha", "user", "look up foo-bar"),
        ("alpha", "user", "install v1.2"),
        ("alpha", "user", "open a/b"),
        ("alpha", "user", "select color red"),
        ("alpha", "user", "type re\"dact"),
        ("alpha", "user", "search 東京/大阪"),
    ]);

    for (query, matched_text) in [
        ("foo-bar", "**foo-bar**"),
        ("v1.2", "**v1.2**"),
        ("a/b", "**a/b**"),
        ("color:red", "**color red**"),
        ("re\"dact", "**re\"dact**"),
        ("東京/大阪", "**東京/大阪**"),
        ("!!! foo-bar", "**foo-bar**"),
    ] {
        let output = std::process::Command::new(common::client_bin())
            .arg("-d")
            .arg(dir.path())
            .arg("--no-encrypt")
            .args(["search", query])
            .output()
            .expect("client search did not run");

        assert!(
            output.status.success(),
            "query {query:?} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.contains(matched_text) && stdout.contains("1 hits."),
            "expected one hit for {query:?} containing {matched_text:?}, got: {stdout}"
        );
    }
}

#[test]
fn search_punctuation_only_query_exits_two_as_empty() {
    let dir = common::seed_search_db(&[("alpha", "user", "hello")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .args(["search", "!!!"])
        .output()
        .expect("client search did not run");

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("no words to search for"),
        "stderr: {stderr}"
    );
}

#[test]
fn search_prints_nothing_of_a_stored_escape_sequence_a_match_falls_inside() {
    let dir = common::seed_search_db(&[("alpha", "user", "before \u{1b}]52;c;redact\u{7} after")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .args(["search", "redact"])
        .output()
        .expect("client search did not run");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let body: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with("  "))
        .collect();
    assert_eq!(body, ["  before  after"], "stdout: {stdout:?}");
    assert!(stdout.contains("1 hits."), "stdout: {stdout:?}");
}

#[test]
fn search_drops_a_term_of_combining_marks_alone() {
    let dir = common::seed_search_db(&[("alpha", "user", "hello world")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .args(["search", "hello \u{345}"])
        .output()
        .expect("client search did not run");

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("**hello**") && stdout.contains("1 hits."),
        "stdout: {stdout}"
    );
}

#[test]
fn search_no_hits_exits_zero() {
    let dir = common::seed_search_db(&[("alpha", "user", "hello world")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .arg("search")
        .arg("zzznothing")
        .output()
        .expect("client search did not run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("0 hits."));
}

#[test]
fn search_query_parse_error_exits_two() {
    let dir = common::seed_search_db(&[("alpha", "user", "hello")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .arg("search")
        .arg("role:bogus x")
        .output()
        .expect("client search did not run");

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("\"bogus\" is not a role"),
        "stderr: {stderr}"
    );
}

#[test]
fn search_json_output_is_parseable_array() {
    let dir = common::seed_search_db(&[
        ("alpha", "user", "redact this"),
        ("alpha", "assistant", "redaction done"),
    ]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .arg("search")
        .arg("redact")
        .arg("--json")
        .output()
        .expect("client search did not run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&stdout).expect("output was not valid JSON");
    let arr = value.as_array().expect("expected JSON array");
    assert_eq!(arr.len(), 2);
    assert!(arr[0]["snippet"].is_string());
    assert!(arr[0]["preview_text"].is_string());
    assert!(arr[0]["score"].is_number());
}

#[test]
fn search_json_keeps_its_fields_and_raw_highlight_markers() {
    let dir = common::seed_search_db(&[("alpha", "user", "please redact the redaction log")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .args(["search", "redact", "--json"])
        .output()
        .expect("client search did not run");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let hit = value[0].as_object().expect("expected one hit object");
    let mut keys: Vec<&str> = hit.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "message_id",
            "preview_text",
            "role",
            "score",
            "session_display_name",
            "session_id",
            "snippet",
            "timestamp"
        ]
    );
    let marked = "please \u{1}redact\u{2} the \u{1}redaction\u{2} log";
    assert_eq!(hit["snippet"], marked);
    assert_eq!(hit["preview_text"], marked);
    assert_eq!(hit["session_id"], "sess-alpha");
    assert_eq!(hit["session_display_name"], "alpha");
    assert_eq!(hit["message_id"], 0);
    assert_eq!(hit["role"], "user");
    assert_eq!(hit["timestamp"], "2026-01-01T00:00:00Z");
}

#[test]
fn search_a_stored_row_with_a_corrupt_role_fails_as_a_database_error() {
    let dir = common::seed_search_db(&[
        ("alpha", "user", "nothing here"),
        ("alpha", "wizard", "redact this"),
    ]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .args(["search", "redact"])
        .output()
        .expect("client search did not run");

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("message 1 of session sess-alpha"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("the search after m:"), "stderr: {stderr}");
    assert_eq!(
        stderr.matches("wizard").count(),
        1,
        "the cause must print once, stderr: {stderr}"
    );
}

#[test]
fn search_a_storage_failure_is_a_database_error_and_not_a_query_error() {
    let dir = common::seed_search_db(&[("alpha", "user", "redact this")]);
    rusqlite::Connection::open(dir.path().join("data.db"))
        .unwrap()
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE sessions;")
        .unwrap();

    for query in ["session:alpha redact", "redact"] {
        let output = std::process::Command::new(common::client_bin())
            .arg("-d")
            .arg(dir.path())
            .arg("--no-encrypt")
            .args(["search", query])
            .output()
            .expect("client search did not run");

        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{query:?} stderr: {stderr}");
        assert!(
            stderr.contains("no such table"),
            "{query:?} stderr: {stderr}"
        );
        assert!(
            !stderr.contains("the search after m:"),
            "{query:?} stderr: {stderr}"
        );
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
fn search_json_hits(dir: &tempfile::TempDir, query: &str) -> Vec<serde_json::Value> {
    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .args(["search", query, "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn search_json_drops_a_marker_character_stored_in_the_message() {
    let dir = common::seed_search_db(&[("alpha", "user", "a\u{1}b redact c")]);

    let hits = search_json_hits(&dir, "redact");

    let marked = "ab \u{1}redact\u{2} c";
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["snippet"], marked);
    assert_eq!(hits[0]["preview_text"], marked);
}

#[test]
fn search_json_marks_matches_at_both_ends_of_a_message() {
    let dir = common::seed_search_db(&[("alpha", "user", "redact this then redact")]);

    let hits = search_json_hits(&dir, "redact");

    let marked = "\u{1}redact\u{2} this then \u{1}redact\u{2}";
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["snippet"], marked);
    assert_eq!(hits[0]["preview_text"], marked);
}

#[test]
fn search_full_prints_highlight_text() {
    let dir = common::seed_search_db(&[("alpha", "user", "remember to redact PII before sending")]);

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .arg("--no-encrypt")
        .arg("search")
        .arg("redact")
        .arg("--full")
        .output()
        .expect("client search did not run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("**redact**"),
        "expected ** delimiters around 'redact', got: {stdout}"
    );
}

#[test]
fn cli_dash_m_still_reads_stdin_as_prompt_with_no_attachment() {
    let data_dir = tempfile::tempdir().expect("data-dir");

    let mut child = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(data_dir.path())
        .arg("--no-encrypt")
        .arg("--api-url")
        .arg("http://127.0.0.1:1/v1")
        .arg("-m")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn client");
    child
        .stdin
        .as_mut()
        .expect("stdin handle")
        .write_all(b"prompt text")
        .expect("write stdin");
    let output = child.wait_with_output().expect("wait");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("file not found") && !stderr.contains("@stdin"),
        "expected no file-pipeline activity for -m -; stderr: {stderr}"
    );
    assert!(
        !output.status.success(),
        "expected streaming to fail against unreachable API"
    );
}

#[test]
fn note_flag_round_trips_into_overrides() {
    let args = Args::try_parse_from(["admc", "--note", "stay terse"]).unwrap();
    let overrides = args.cli_overrides();
    assert_eq!(overrides.author_note.as_deref(), Some("stay terse"));
    assert_eq!(overrides.author_note_depth, None);
}

#[test]
fn note_depth_flag_round_trips_into_overrides() {
    let args = Args::try_parse_from(["admc", "--note", "x", "--note-depth", "6"]).unwrap();
    let overrides = args.cli_overrides();
    assert_eq!(overrides.author_note_depth, Some(6));
}

#[test]
fn note_top_flag_round_trips_into_overrides() {
    let args = Args::try_parse_from(["admc", "--note", "x", "--note-top"]).unwrap();
    let overrides = args.cli_overrides();
    assert_eq!(overrides.author_note_depth, Some(0));
}

#[test]
fn note_placement_flags_require_note_text() {
    for args in [&["--note-depth", "3"][..], &["--note-top"][..]] {
        let output = std::process::Command::new(common::client_bin())
            .args(args)
            .args(["-m", "hello"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("--note <NOTE>"), "{stderr}");
    }
}

#[test]
fn debug_log_redacts_current_and_archived_passkeys() {
    for equals_form in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let log = dir.path().join("debug.log");
        let mut command = std::process::Command::new(common::client_bin());
        command
            .env_remove("ADAMANTINE_PASSKEY")
            .env_remove("ADAMANTINE_ARCHIVED_PASSKEY");
        command
            .arg("--data")
            .arg(&data_dir)
            .arg("--debug")
            .arg(&log);
        if equals_form {
            command.arg("--passkey=current-secret");
        } else {
            command.args(["--passkey", "current-secret"]);
        }
        command.args(["recover", "verify"]);
        if equals_form {
            command.arg("--archived-passkey=archived-secret");
        } else {
            command.args(["--archived-passkey", "archived-secret"]);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let contents = std::fs::read_to_string(log).unwrap();
        assert!(
            !contents.contains("current-secret"),
            "current passkey leaked into diagnostics"
        );
        assert!(
            !contents.contains("archived-secret"),
            "archived passkey leaked into diagnostics"
        );
        assert!(contents.contains("recover verify"));
    }
}

#[test]
fn debug_log_hides_secrets_and_private_text() {
    let bearer = "[auth]\ntype = \"bearer\"\ntoken = \"hunter2\"\n";
    for (config, api_url) in [
        ("auth = \"hunter2\"\n", "http://127.0.0.1:1/v1"),
        (bearer, "http://ann:hunter2@127.0.0.1:1/v1"),
        (bearer, "http://ann:)hunter2@127.0.0.1:1/v1"),
        (bearer, "HTTP://ann:hunter2@127.0.0.1:1/v1"),
        (bearer, "ann:hunter2@127.0.0.1:1/v1"),
        (bearer, "http://127.0.0.1:1/v1?key=hunter2"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("debug.log");
        let data_dir = dir.path().join("data");
        std::fs::create_dir(&data_dir).unwrap();
        std::fs::write(data_dir.join("config.toml"), config).unwrap();
        std::fs::write(data_dir.join("data.db"), []).unwrap();

        let output = std::process::Command::new(common::client_bin())
            .env("ADAMANTINE_AUTH_BEARER_TOKEN", "hunter2")
            .arg("--data")
            .arg(&data_dir)
            .arg("--debug")
            .arg(&log)
            .args(["--log-filter", "trace", "--no-encrypt"])
            .args(["-m", "my diary", "--system-prompt=my diary"])
            .args(["--scenario", "my diary", "--note", "my diary"])
            .args(["--api-url", api_url])
            .output()
            .unwrap();

        assert!(!output.status.success(), "{api_url}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("hunter2"), "{api_url}: {stderr}");
        let contents = std::fs::read_to_string(log).unwrap();
        let leaks: Vec<_> = contents
            .lines()
            .filter(|line| line.contains("hunter2") || line.contains("diary"))
            .collect();
        assert!(leaks.is_empty(), "{api_url}: {leaks:#?}");
        assert!(
            contents.contains(
                "--data --no-encrypt --message --system-prompt --note --api-url --scenario \
                 --debug --log-filter"
            ),
            "{contents}"
        );
    }
}

#[cfg(unix)]
#[test]
fn legacy_migration_passkey_is_only_in_child_environment() {
    let sandbox = tempfile::tempdir().unwrap();
    let executable = sandbox.path().join("admc");
    common::copy_executable(&common::client_bin(), &executable);
    common::executable_script(
        sandbox.path(),
        "migrate",
        r#"printf '%s\n' "$@" > "$MIGRATION_ARGS_PATH"
printf '%s' "$LIBLLM_PASSKEY" > "$MIGRATION_ENV_PATH"
exit 7"#,
    );
    let data_dir = sandbox.path().join("data");
    std::fs::create_dir_all(data_dir.join("sessions")).unwrap();
    std::fs::write(data_dir.join("sessions/session.json"), "{}").unwrap();
    std::fs::write(data_dir.join("config.toml"), "").unwrap();
    std::fs::write(
        data_dir.join(".salt"),
        [1; adamantine_core::crypto::SALT_LEN],
    )
    .unwrap();
    let args_path = sandbox.path().join("migration.args");
    let env_path = sandbox.path().join("migration.env");
    let selected_passkey = "migration-test-passkey";
    let output = std::process::Command::new(executable)
        .arg("--data")
        .arg(&data_dir)
        .args(["--passkey", selected_passkey, "-m", "hello"])
        .env("ADAMANTINE_PASSKEY", "superseded-test-passkey")
        .env("MIGRATION_ARGS_PATH", &args_path)
        .env("MIGRATION_ENV_PATH", &env_path)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("Migration failed with exit code: 7"),
        "stderr: {stderr}"
    );
    let args = std::fs::read_to_string(args_path).unwrap();
    assert!(
        args == format!("-d\n{}\n", data_dir.display()),
        "migration argv must contain only the data-directory override"
    );
    let passkey = std::fs::read_to_string(env_path).unwrap();
    assert!(
        passkey == selected_passkey,
        "migration did not receive the selected passkey via its environment"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_migration_and_the_following_session_share_one_askpass_result() {
    let sandbox = common::temp_dir();
    let executable = sandbox.path().join("admc");
    common::copy_executable(&common::client_bin(), &executable);
    let seed = common::temp_dir();
    let (opened, keys) = adamantine_app::data_dir::set_up_passkey(
        seed.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    drop(opened);
    let data = sandbox.path().join("data");
    std::fs::create_dir_all(data.join("sessions")).unwrap();
    std::fs::write(data.join("sessions/session.json"), "{}").unwrap();
    std::fs::copy(seed.path().join(".salt"), data.join(".salt")).unwrap();

    // Stand in for the 3.x utility. Enforce its input contract and install its expected output.
    common::executable_script(
        sandbox.path(),
        "migrate",
        r#"[ "$1" = "-d" ] && [ "$LIBLLM_PASSKEY" = "test-passkey" ] || exit 7
cp "$MIGRATED_DATABASE" "$2/data.db""#,
    );
    let askpass = common::askpass_script(
        sandbox.path(),
        r#"echo invoked >> "$ASKPASS_LOG"
echo test-passkey"#,
    );
    let log = sandbox.path().join("askpass.log");
    let mut command = std::process::Command::new(executable);
    command
        .arg("-d")
        .arg(&data)
        .env_remove("ADAMANTINE_PASSKEY")
        .env("ADAMANTINE_ASKPASS", askpass)
        .env("ASKPASS_LOG", &log)
        .env("MIGRATED_DATABASE", seed.path().join("data.db"));

    let (stderr, _) = send_one_message(command).await;

    assert!(stderr.contains("Migration complete."), "{stderr}");
    assert_eq!(std::fs::read_to_string(log).unwrap(), "invoked\n");
    let db = Database::open_for_reading(&data.join("data.db"), Some(keys.db_key())).unwrap();
    assert_eq!(db.list_sessions().unwrap().len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn askpass_unlocks_an_encrypted_directory_and_saves_a_message() {
    let dir = common::temp_dir();
    let (opened, keys) = adamantine_app::data_dir::set_up_passkey(
        dir.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    drop(opened);
    let tools = common::temp_dir();
    let askpass = common::askpass_script(tools.path(), "echo test-passkey");
    let mut command = std::process::Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(dir.path())
        .env_remove("ADAMANTINE_PASSKEY")
        .env("ADAMANTINE_ASKPASS", askpass);

    let (stderr, _) = send_one_message(command).await;

    let id = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Session: "))
        .expect("the command printed a saved session ID");
    let db = Database::open_for_reading(&dir.path().join("data.db"), Some(keys.db_key())).unwrap();
    assert_eq!(
        db.load_session(id)
            .expect("read saved session")
            .tree
            .node_count(),
        2
    );
}

#[test]
fn a_missing_askpass_program_is_reported_for_a_saved_message() {
    let dir = common::temp_dir();
    adamantine_app::data_dir::set_up_passkey(
        dir.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    let tools = common::temp_dir();
    let missing = tools.path().join("missing-askpass");
    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["-m", "hi"])
        .env_remove("ADAMANTINE_PASSKEY")
        .env("ADAMANTINE_ASKPASS", &missing)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("{} could not be run", missing.display())),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn passkey_is_rejected_for_plaintext_data_directory() {
    let dir = common::temp_dir();
    let sessions_dir = dir.path().join("sessions");
    std::fs::create_dir(&sessions_dir).unwrap();
    std::fs::write(sessions_dir.join("session.json"), "{}").unwrap();
    for command in [
        ["recover", "list"].as_slice(),
        ["db", "sql", "--write", "SELECT 1;"].as_slice(),
    ] {
        let output = std::process::Command::new(common::client_bin())
            .arg("-d")
            .arg(dir.path())
            .args(["--passkey", "pw"])
            .args(command)
            .output()
            .expect("spawn client");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{command:?}: {stderr}");
        assert!(
            stderr.contains("--passkey cannot be used: the data directory has no .salt file"),
            "{command:?}: {stderr}"
        );
    }
}

#[tokio::test]
async fn a_run_takes_the_url_from_its_flag_and_the_token_from_the_environment() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("data: {\"choices\":[{\"text\":\"ok\"}]}\n\ndata: [DONE]\n\n"),
        )
        .mount(&server)
        .await;
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("data.db"), []).unwrap();
    std::fs::write(
        data.path().join("config.toml"),
        "api_url = \"http://127.0.0.1:1/config\"\n\
         [auth]\ntype = \"bearer\"\ntoken = \"from-config\"\n",
    )
    .unwrap();

    let output = tokio::process::Command::new(common::client_bin())
        .env("ADAMANTINE_API_URL", "http://127.0.0.1:1/environment")
        .env("ADAMANTINE_AUTH_BEARER_TOKEN", "from-environment")
        .arg("--data")
        .arg(data.path())
        .args(["--no-encrypt", "-m", "hello", "--api-url", &server.uri()])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .unwrap();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests[0].headers["authorization"],
        "Bearer from-environment"
    );
}

#[tokio::test]
async fn continuing_a_session_uses_its_preset_with_per_run_flags() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let mut db = Database::open(&db_path, None).unwrap();
    db.insert_session("existing", &Session::default(), None)
        .unwrap();
    let preset = sampling_presets::create(
        &db,
        "For this session",
        &SamplingParams {
            top_k: 19,
            temperature: 0.52,
            ..SamplingParams::default()
        },
    )
    .unwrap();
    db.set_session_sampling_preset("existing", preset).unwrap();
    db.save_sampling_preset(
        DEFAULT_SAMPLING_PRESET_ID,
        DEFAULT_SAMPLING_PRESET_NAME,
        &SamplingParams {
            top_k: 28,
            ..SamplingParams::default()
        },
    )
    .unwrap();
    drop(db);

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;

    for args in [
        &["--continue", "existing", "--temperature", "0.21"][..],
        &["--continue", "existing"],
        &[],
    ] {
        let mut command = std::process::Command::new(common::client_bin());
        command
            .arg("-d")
            .arg(data.path())
            .args(["--no-encrypt", "--api-url", &server.uri(), "-m", "hello"])
            .args(args)
            .env_remove("ADAMANTINE_PASSKEY");
        let output = tokio::task::spawn_blocking(move || command.output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr),
        );
    }

    let requests = server.received_requests().await.unwrap();
    let sampling: Vec<_> = requests
        .iter()
        .filter(|request| request.url.path() == "/completions")
        .map(|request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            (
                body["temperature"].as_f64().unwrap(),
                body["top_k"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(sampling, [(0.21, 19), (0.52, 19), (0.8, 28)]);

    let db = Database::open_for_reading(&db_path, None).unwrap();
    let new = db
        .list_sessions()
        .unwrap()
        .into_iter()
        .find(|session| session.id != "existing")
        .unwrap();
    assert_eq!(
        db.session_sampling_preset(&new.id).unwrap().id,
        DEFAULT_SAMPLING_PRESET_ID,
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
/// Sends one message to a mock server and returns what the run printed to stderr together with
/// the request body it sent. `command` carries everything but the connection and the message.
async fn send_one_message(mut command: std::process::Command) -> (String, serde_json::Value) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;
    command
        .args(["--api-url", &server.uri(), "-m", "hello"])
        .stdin(std::process::Stdio::null());
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "stderr: {stderr}");
    let requests = server.received_requests().await.unwrap();
    let request = requests
        .iter()
        .find(|request| request.url.path() == "/completions")
        .unwrap();
    (stderr, serde_json::from_slice(&request.body).unwrap())
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
fn temperature_and_top_k(body: &serde_json::Value) -> (f64, i64) {
    (
        body["temperature"].as_f64().unwrap(),
        body["top_k"].as_i64().unwrap(),
    )
}

const LOCKED_PRESET_NOTICE: &str =
    "using built-in sampling because the Default preset is in the encrypted database";

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
fn encrypted_directory_with_default(dir: &std::path::Path, params: &SamplingParams) {
    let (opened, _keys) = adamantine_app::data_dir::set_up_passkey(
        dir,
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    opened
        .database
        .save_sampling_preset(
            DEFAULT_SAMPLING_PRESET_ID,
            DEFAULT_SAMPLING_PRESET_NAME,
            params,
        )
        .unwrap();
}

#[tokio::test]
async fn a_run_without_a_session_on_a_locked_directory_prefers_unimported_config_sampling() {
    let data = tempfile::tempdir().unwrap();
    encrypted_directory_with_default(
        data.path(),
        &SamplingParams {
            temperature: 0.11,
            ..SamplingParams::default()
        },
    );
    std::fs::write(
        data.path().join("config.toml"),
        "[sampling]\ntemperature = 0.5\ntop_k = 12\n",
    )
    .unwrap();

    let mut command = std::process::Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data.path())
        .args(["--top-k", "3"])
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS");
    let (stderr, body) = send_one_message(command).await;

    assert_eq!(temperature_and_top_k(&body), (0.5, 3));
    assert!(!stderr.contains(LOCKED_PRESET_NOTICE), "stderr: {stderr}");
}

#[tokio::test]
async fn a_run_without_a_session_on_a_locked_directory_says_it_uses_built_in_sampling() {
    let data = tempfile::tempdir().unwrap();
    encrypted_directory_with_default(
        data.path(),
        &SamplingParams {
            temperature: 0.11,
            ..SamplingParams::default()
        },
    );

    let mut command = std::process::Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data.path())
        .args(["--top-k", "3"])
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS");
    let (stderr, body) = send_one_message(command).await;

    assert_eq!(temperature_and_top_k(&body), (0.8, 3));
    assert_eq!(
        stderr.matches(LOCKED_PRESET_NOTICE).count(),
        1,
        "stderr: {stderr}"
    );
}

/// `admc -m` without `--data`, sandboxed so that the platform default data directory is
/// `<home>/adamantine`. Only Linux lets the environment move that directory.
#[cfg(target_os = "linux")]
fn default_directory_run(home: &std::path::Path) -> std::process::Command {
    let mut command = std::process::Command::new(common::client_bin());
    command
        .env("XDG_DATA_HOME", home)
        .env("ADAMANTINE_DEV_DEFAULT_DATA_DIR", "1")
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS");
    command
}

#[cfg(target_os = "linux")]
#[test]
fn a_plaintext_default_directory_names_the_flags_that_open_it() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    drop(adamantine_app::data_dir::set_up_plaintext(&data).unwrap());
    let card = home.path().join("card.json");
    std::fs::write(&card, "{}").unwrap();
    let card = card.to_str().unwrap();
    let flags = format!("--data '{}' --no-encrypt", data.display());

    for arguments in [
        ["recover", "list"].as_slice(),
        &["recover", "rebuild-index"],
        &["db", "sql", "SELECT 1"],
        &["db", "sql", "--write", "SELECT 1"],
        &["search", "hello"],
        &["preset", "list", "--kind", "sampling"],
        &["import", card],
    ] {
        let output = default_directory_run(home.path())
            .args(arguments)
            .output()
            .unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{arguments:?}");
        assert!(stderr.contains(&flags), "{arguments:?}: {stderr}");
        assert!(!stderr.contains("passkey"), "{arguments:?}: {stderr}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn config_sampling_keeps_applying_after_its_import_into_a_plaintext_directory() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[sampling]\ntemperature = 0.5\n").unwrap();
    let before_import = send_one_message(default_directory_run(home.path())).await;
    assert_eq!(temperature_and_top_k(&before_import.1), (0.5, 40));
    assert!(!data.join("data.db").exists());

    drop(adamantine_app::data_dir::set_up_plaintext(&data).unwrap());
    assert!(
        !std::fs::read_to_string(data.join("config.toml"))
            .unwrap()
            .contains("sampling")
    );
    let database = std::fs::read(data.join("data.db")).unwrap();
    let mut command = default_directory_run(home.path());
    command.args(["--top-k", "7"]);
    let (stderr, body) = send_one_message(command).await;

    assert_eq!(temperature_and_top_k(&body), (0.5, 7));
    assert!(!stderr.contains(LOCKED_PRESET_NOTICE), "stderr: {stderr}");
    assert_eq!(std::fs::read(data.join("data.db")).unwrap(), database);
    assert!(!data.join(".salt").exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_on_an_unmigrated_directory_honours_3x_preset_names() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    drop(adamantine_app::data_dir::set_up_plaintext(&data).unwrap());
    rewind_schema(
        &rusqlite::Connection::open(data.join("data.db")).unwrap(),
        12,
    )
    .unwrap();
    std::fs::write(
        data.join("config.toml"),
        "instruct_preset = \"chatml\"\nreasoning_preset = \"\"\n",
    )
    .unwrap();
    let database = std::fs::read(data.join("data.db")).unwrap();

    let (stderr, body) = send_one_message(default_directory_run(home.path())).await;

    let prompt = body["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("<|im_start|>user\nhello<|im_end|>"),
        "{prompt}"
    );
    assert!(
        !stderr.contains("is not available to this run"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read(data.join("data.db")).unwrap(), database);
    assert_eq!(
        std::fs::read_to_string(data.join("config.toml")).unwrap(),
        "instruct_preset = \"chatml\"\nreasoning_preset = \"\"\n"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_on_a_migrated_directory_resolves_presets_only_by_uuid() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    drop(adamantine_app::data_dir::set_up_plaintext(&data).unwrap());
    std::fs::write(data.join("config.toml"), "instruct_preset = \"chatml\"\n").unwrap();

    let (stderr, body) = send_one_message(default_directory_run(home.path())).await;

    assert_eq!(body["prompt"], "[INST]hello[/INST]", "{body}");
    assert!(
        stderr.contains(
            "the preset \"chatml\" named by instruct_preset in config.toml is not available to \
             this run; using Mistral V3-Tekken."
        ),
        "stderr: {stderr}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_reads_the_encrypted_default_with_an_askpass_key() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    encrypted_directory_with_default(
        &data,
        &SamplingParams {
            temperature: 0.11,
            top_k: 9,
            ..SamplingParams::default()
        },
    );
    let askpass = common::askpass_script(home.path(), "echo test-passkey");

    let mut command = default_directory_run(home.path());
    command.env("ADAMANTINE_ASKPASS", askpass);
    let (stderr, body) = send_one_message(command).await;

    assert_eq!(temperature_and_top_k(&body), (0.11, 9));
    assert!(!stderr.contains(LOCKED_PRESET_NOTICE), "stderr: {stderr}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_survives_a_wrong_askpass_key_and_says_so() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    encrypted_directory_with_default(
        &data,
        &SamplingParams {
            temperature: 0.11,
            ..SamplingParams::default()
        },
    );
    let askpass = common::askpass_script(home.path(), "echo not-the-passkey");

    let mut command = default_directory_run(home.path());
    command.env("ADAMANTINE_ASKPASS", askpass);
    let (stderr, body) = send_one_message(command).await;

    assert_eq!(temperature_and_top_k(&body), (0.8, 40));
    assert!(
        stderr.contains("ADAMANTINE_ASKPASS does not open"),
        "stderr: {stderr}"
    );
    assert_eq!(
        stderr.matches(LOCKED_PRESET_NOTICE).count(),
        1,
        "stderr: {stderr}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_survives_a_failing_askpass_and_keeps_config_sampling() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    encrypted_directory_with_default(&data, &SamplingParams::default());
    std::fs::write(data.join("config.toml"), "[sampling]\ntemperature = 0.5\n").unwrap();
    let askpass = common::askpass_script(home.path(), "echo vault-is-locked >&2; exit 1");

    let mut command = default_directory_run(home.path());
    command.env("ADAMANTINE_ASKPASS", askpass);
    let (stderr, body) = send_one_message(command).await;

    assert_eq!(temperature_and_top_k(&body), (0.5, 40));
    assert_eq!(stderr.matches("Warning:").count(), 1, "stderr: {stderr}");
    assert!(stderr.contains("vault-is-locked"), "stderr: {stderr}");
    assert!(!stderr.contains(LOCKED_PRESET_NOTICE), "stderr: {stderr}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_survives_a_directory_it_cannot_read() {
    type Damage = fn(&std::path::Path);
    let cases: [(&str, Damage, &str); 3] = [
        (
            "a plaintext data.db that is not a database",
            |data| std::fs::write(data.join("data.db"), [0x5a; 4096]).unwrap(),
            "file is not a database",
        ),
        (
            "a data.db that cannot be inspected",
            |data| std::os::unix::fs::symlink("data.db", data.join("data.db")).unwrap(),
            "failed to inspect",
        ),
        (
            "a remembered device whose salt has the wrong length",
            |data| {
                std::fs::write(data.join("data.db"), [0x5a; 4096]).unwrap();
                std::fs::write(data.join(".salt"), b"short").unwrap();
                std::fs::write(
                    data.join("config.toml"),
                    "[unlock]\nremember_device = true\n",
                )
                .unwrap();
            },
            "salt",
        ),
    ];

    for (case, damage, problem) in cases {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("adamantine");
        std::fs::create_dir(&data).unwrap();
        damage(&data);

        let (stderr, body) = send_one_message(default_directory_run(home.path())).await;

        assert_eq!(temperature_and_top_k(&body), (0.8, 40), "{case}");
        assert_eq!(
            stderr.matches("Warning:").count(),
            1,
            "{case}, stderr: {stderr}"
        );
        assert!(stderr.contains(problem), "{case}, stderr: {stderr}");
        assert!(
            !stderr.contains(LOCKED_PRESET_NOTICE),
            "{case}, stderr: {stderr}"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_session_never_migrates_an_older_database() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data).unwrap();
    rusqlite::Connection::open(data.join("data.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version VALUES (13);",
        )
        .unwrap();
    let config = "[sampling]\ntemperature = 0.5\n";
    std::fs::write(data.join("config.toml"), config).unwrap();
    let database = std::fs::read(data.join("data.db")).unwrap();

    let (_stderr, body) = send_one_message(default_directory_run(home.path())).await;

    assert_eq!(temperature_and_top_k(&body), (0.5, 40));
    assert_eq!(std::fs::read(data.join("data.db")).unwrap(), database);
    assert_eq!(
        std::fs::read_to_string(data.join("config.toml")).unwrap(),
        config
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
fn write_preset_file(data: &std::path::Path, folder: &str, stem: &str, json: &str) {
    let folder = data.join("presets").join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{stem}.json")), json).unwrap();
    // An empty file is a database no migration has run on, which marks the directory as one of
    // ours.
    let database = data.join("data.db");
    if !database.exists() {
        std::fs::write(database, "").unwrap();
    }
}

fn plaintext_run(data: &std::path::Path) -> std::process::Command {
    let mut command = std::process::Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data)
        .arg("--no-encrypt")
        .env_remove("ADAMANTINE_PASSKEY");
    command
}

#[tokio::test]
async fn the_template_flag_names_an_imported_preset() {
    let data = tempfile::tempdir().unwrap();
    write_preset_file(
        data.path(),
        "instruct",
        "My Template",
        r#"{"name":"ignored","input_sequence":"<mine>","output_sequence":"<reply>"}"#,
    );

    let mut command = plaintext_run(data.path());
    command.args(["-t", "My Template"]);
    let (_stderr, body) = send_one_message(command).await;

    let prompt = body["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("<mine>hello") && prompt.ends_with("<reply>"),
        "{prompt}"
    );
}

#[test]
fn the_template_flag_refuses_a_name_in_another_case() {
    let data = tempfile::tempdir().unwrap();
    write_preset_file(data.path(), "instruct", "My Template", r#"{"name":"x"}"#);

    let output = plaintext_run(data.path())
        .args(["-t", "my template", "--api-url", "http://127.0.0.1:9/v1"])
        .args(["-m", "hello"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("spawn client");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("unknown instruct preset \"my template\"; valid names: ")
            && stderr.contains("My Template"),
        "stderr: {stderr}"
    );
}

#[test]
fn an_unknown_template_name_fails_and_lists_the_valid_names() {
    let data = tempfile::tempdir().unwrap();
    write_preset_file(data.path(), "instruct", "My Template", r#"{"name":"x"}"#);

    let output = plaintext_run(data.path())
        .args(["-t", "llama2", "--api-url", "http://127.0.0.1:9/v1"])
        .args(["-m", "hello"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("spawn client");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "unknown instruct preset \"llama2\"; valid names: Alpaca, ChatML, Llama 3 Instruct, \
             Mistral V3-Tekken, My Template, Phi, Raw"
        ),
        "stderr: {stderr}"
    );
}

#[tokio::test]
async fn importing_preset_files_rewrites_the_config_and_names_the_unreadable_ones() {
    let data = tempfile::tempdir().unwrap();
    write_preset_file(
        data.path(),
        "instruct",
        "My Template",
        r#"{"name":"x","input_sequence":"<mine>"}"#,
    );
    write_preset_file(data.path(), "reasoning", "Broken", "{ not json");
    std::fs::write(
        data.path().join("config.toml"),
        "# keep me\ninstruct_preset = \"my template\" # and me\nreasoning_preset = \"OFF\"\n",
    )
    .unwrap();

    let (stderr, body) = send_one_message(plaintext_run(data.path())).await;

    assert!(
        body["prompt"].as_str().unwrap().contains("<mine>hello"),
        "{body}"
    );
    let broken = data.path().join("presets/reasoning/Broken.json");
    assert!(
        stderr.contains(&broken.display().to_string()),
        "stderr: {stderr}"
    );
    let warning = stderr
        .lines()
        .find(|line| line.contains("was not imported and stays on disk"))
        .unwrap();
    assert!(
        warning.contains("the file is not a valid preset"),
        "{warning}"
    );
    assert_eq!(
        warning.matches("key must be a string").count(),
        1,
        "{warning}"
    );
    assert!(broken.exists());
    assert!(
        !data
            .path()
            .join("presets/instruct/My Template.json")
            .exists()
    );
    let config = std::fs::read_to_string(data.path().join("config.toml")).unwrap();
    assert!(config.starts_with("# keep me\n"), "{config}");
    assert!(config.contains("# and me"), "{config}");
    assert!(!config.contains("my template"), "{config}");
    assert!(!config.contains("OFF"), "{config}");
    for line in config.lines().filter(|line| line.contains("_preset = ")) {
        let value = line.split('"').nth(1).unwrap();
        uuid::Uuid::parse_str(value).unwrap();
    }
}

#[tokio::test]
async fn a_configured_preset_that_is_not_stored_warns_and_the_run_uses_the_default() {
    let data = tempfile::tempdir().unwrap();
    drop(adamantine_app::data_dir::set_up_plaintext(data.path()).unwrap());
    let gone = uuid::Uuid::new_v4();
    std::fs::write(
        data.path().join("config.toml"),
        format!("instruct_preset = \"{gone}\"\n"),
    )
    .unwrap();

    let (stderr, body) = send_one_message(plaintext_run(data.path())).await;

    assert!(
        stderr.contains(&format!(
            "the preset \"{gone}\" named by instruct_preset in config.toml is not available to \
             this run; using Mistral V3-Tekken."
        )),
        "stderr: {stderr}"
    );
    assert_eq!(body["prompt"], "[INST]hello[/INST]", "{body}");
}

#[tokio::test]
async fn a_regex_table_added_after_the_import_is_saved_beside_the_config_and_named_on_stderr() {
    let data = tempfile::tempdir().unwrap();
    drop(adamantine_app::data_dir::set_up_plaintext(data.path()).unwrap());
    let table = "# added late\n[[regex]]\nname = \"late\"\npattern = \"colour\"\n\
                 replacement = \"color\"\n";
    std::fs::write(data.path().join("config.toml"), table).unwrap();

    let (stderr, _body) = send_one_message(plaintext_run(data.path())).await;

    let saved: Vec<_> = std::fs::read_dir(data.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("regex-rules-not-imported-")
        })
        .collect();
    let [file] = saved.as_slice() else {
        panic!("expected one saved file, found {saved:?}; stderr: {stderr}");
    };
    assert_eq!(std::fs::read_to_string(file).unwrap(), table);
    assert!(
        stderr.contains(&format!(
            "the removed [[regex]] entries are saved in {}",
            file.display()
        )),
        "stderr: {stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(data.path().join("config.toml")).unwrap(),
        ""
    );
}

#[test]
fn a_writing_run_imports_the_config_macros_once_and_names_each_rename_on_stderr() {
    let data = tempfile::tempdir().unwrap();
    drop(adamantine_app::data_dir::set_up_plaintext(data.path()).unwrap());
    let connection = rusqlite::Connection::open(data.path().join("data.db")).unwrap();
    rewind_schema(&connection, 24).unwrap();
    drop(connection);
    let config = data.path().join("config.toml");
    std::fs::write(
        &config,
        "tls_skip_verify = false # kept\n[macros]\ntr = \"Translate {{1}}\"\n\
         TR = \"{{0}} stays invalid\"\n\"two  words\" = \"{{}}\"\n\"\" = \"nameless\"\n",
    )
    .unwrap();
    let run = |command: &[&str]| {
        let output = plaintext_run(data.path()).args(command).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{command:?}: {stderr}");
        (String::from_utf8_lossy(&output.stdout).into_owned(), stderr)
    };

    let (_, stderr) = run(&["db", "sql", "--write", "SELECT 1;"]);

    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "tls_skip_verify = false # kept\n"
    );
    let renames: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("Warning: Macro "))
        .collect();
    assert_eq!(
        renames,
        [
            r#"Warning: Macro "" was imported as "macro": a macro needs a name"#,
            r#"Warning: Macro "tr" was imported as "tr-2": an earlier macro has that name, ignoring case"#,
            r#"Warning: Macro "two  words" was imported as "two-words": a macro name cannot contain whitespace"#,
        ],
        "stderr: {stderr}"
    );
    let (rows, _) = run(&[
        "db",
        "sql",
        "SELECT name || '=' || template AS row FROM macros ORDER BY name_key;",
    ]);
    let rows: Vec<&str> = rows
        .lines()
        .filter(|line| line.contains('='))
        .map(str::trim_end)
        .collect();
    assert_eq!(
        rows,
        [
            "macro=nameless",
            "TR={{0}} stays invalid",
            "tr-2=Translate {{1}}",
            "two-words={{}}",
        ]
    );
    let (_, stderr) = run(&["db", "sql", "--write", "SELECT 1;"]);
    assert!(
        !stderr.contains("Macro"),
        "a second run reports again: {stderr}"
    );
}

#[tokio::test]
async fn a_continued_one_shot_includes_world_book_entries_and_positions_the_authors_note() {
    let data = tempfile::tempdir().unwrap();
    let mut db = Database::open(&data.path().join("data.db"), None).unwrap();
    let guide_id = db
        .insert_character(&adamantine_core::character::CharacterCard {
            name: "Guide".to_owned(),
            ..Default::default()
        })
        .unwrap();
    let lore = db
        .insert_worldbook(&adamantine_core::worldinfo::WorldBook {
            name: "Lore".to_owned(),
            entries: vec![adamantine_core::worldinfo::Entry {
                title: String::new(),
                keys: vec!["hello".to_owned()],
                content: "The forest is enchanted.".to_owned(),
                secondary_keys: Vec::new(),
                selective: false,
                constant: false,
                enabled: true,
                order: 0,
                depth: 2,
                case_sensitive: false,
            }],
        })
        .unwrap();
    let mut session = Session {
        characters: vec![CharacterAttachment::new(guide_id.clone())],
        worldbooks: vec![lore],
        author_note: Some(adamantine_core::author_note::AuthorNote {
            text: "Write one sentence.".to_owned(),
            depth: 1,
        }),
        ..Session::default()
    };
    session
        .tree
        .push(None, Message::new(Role::Assistant, "Welcome.".to_owned()));
    db.insert_session("existing", &session, None).unwrap();
    drop(db);

    let mut command = plaintext_run(data.path());
    command.args(["--continue", "existing"]);
    let (_, body) = send_one_message(command).await;
    let prompt = body["prompt"].as_str().unwrap();

    let lore = prompt.find("The forest is enchanted.").unwrap();
    let greeting = prompt.find("Welcome.").unwrap();
    let note = prompt.find("Write one sentence.").unwrap();
    let user = prompt.find("hello").unwrap();
    assert!(
        lore < greeting && greeting < note && note < user,
        "{prompt}"
    );
}

#[tokio::test]
async fn a_failed_one_shot_leaves_the_existing_branch_unchanged() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let mut db = Database::open(&db_path, None).unwrap();
    let mut session = Session::default();
    let head = session
        .tree
        .push(None, Message::new(Role::User, "Already here.".to_owned()));
    db.insert_session("existing", &session, None).unwrap();
    drop(db);

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(404).set_body_string("model unavailable"))
        .expect(1)
        .mount(&server)
        .await;
    let mut command = plaintext_run(data.path());
    command.args([
        "--api-url",
        &server.uri(),
        "--continue",
        "existing",
        "-m",
        "new message",
    ]);
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("model unavailable"), "{stderr}");
    // `admc` has no Settings window to send its user to.
    assert!(!stderr.contains("Settings"), "{stderr}");
    assert!(
        stderr.contains("(--api-url, ADAMANTINE_API_URL, or api_url in config.toml)"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());
    let db = Database::open_for_reading(&db_path, None).unwrap();
    let stored = db.load_session("existing").unwrap();
    assert_eq!(stored.tree.head(), Some(head));
    assert_eq!(stored.tree.node_count(), 1);
    assert_eq!(stored.tree.branch_path()[0].content, "Already here.");
}

#[tokio::test]
async fn a_one_shot_reply_the_receive_rules_remove_says_so_without_saving_a_session() {
    let data = tempfile::tempdir().unwrap();
    let db = Database::open(&data.path().join("data.db"), None).unwrap();
    db.append_regex_rule(
        uuid::Uuid::new_v4(),
        &RegexRule {
            name: "Drop everything".to_owned(),
            pattern: "(?s).*".to_owned(),
            replacement: String::new(),
            scopes: [Scope::PromptRecv].into(),
            targets: [Target::Assistant].into(),
            enabled: true,
        },
    )
    .unwrap();
    drop(db);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let mut command = plaintext_run(data.path());
    command.args(["--api-url", &server.uri(), "-m", "hello"]);
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("Your regex rules removed the whole reply"),
        "{stderr}"
    );
    assert!(!stderr.contains("empty reply"), "{stderr}");
    let db = Database::open_for_reading(&data.path().join("data.db"), None).unwrap();
    assert!(db.list_sessions().unwrap().is_empty());
}

#[tokio::test]
async fn an_empty_one_shot_exits_unsuccessfully_without_saving_a_session() -> anyhow::Result<()> {
    check_unsaved_reply("data: [DONE]\n\n", b"", "The model returned an empty reply").await
}

#[tokio::test]
async fn a_reply_that_breaks_off_fails_the_command_without_saving_what_arrived()
-> anyhow::Result<()> {
    const PARTIAL: &str = "data: {\"choices\":[{\"text\":\"partial\"}]}\n\n";
    let server_error =
        format!("{PARTIAL}data: {{\"error\":{{\"code\":500,\"message\":\"model failed\"}}}}\n\n");
    check_unsaved_reply(
        &server_error,
        b"partial",
        "The server stopped with an error: model failed.",
    )
    .await?;
    check_unsaved_reply(PARTIAL, b"partial", "was lost before the reply ended").await
}

/// What `data` holds: every file below it, by path, with its bytes.
#[cfg(target_os = "linux")]
fn files_below(
    data: &std::path::Path,
) -> std::io::Result<std::collections::BTreeMap<String, Vec<u8>>> {
    let mut files = std::collections::BTreeMap::new();
    let mut folders = vec![data.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.display().to_string(), std::fs::read(&path)?);
            }
        }
    }
    Ok(files)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_without_a_database_writes_no_file_and_leaves_out_what_only_a_database_holds()
-> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let data = home.path().join("adamantine");
    std::fs::create_dir(&data)?;
    encrypted_directory_with_default(&data, &SamplingParams::default());
    let not_readable = uuid::Uuid::new_v4();
    std::fs::write(
        data.join("config.toml"),
        format!("worldbooks = [\"{not_readable}\"]\ndefault_persona = \"{not_readable}\"\n"),
    )?;
    let before = files_below(home.path())?;
    let mut command = default_directory_run(home.path());
    command
        .env("HOME", home.path())
        .env("TMPDIR", home.path())
        .current_dir(home.path());

    let (stderr, body) = send_one_message(command).await;

    assert!(!stderr.contains("Session:"), "{stderr}");
    let prompt = body["prompt"].as_str().unwrap_or_default();
    assert!(prompt.contains("hello"), "{prompt}");
    let after = files_below(home.path())?;
    assert!(after == before, "{:?}", after.keys());
    Ok(())
}

/// A server on a port of its own that answers a completion request with `fragments`, each after
/// that many milliseconds, and every other request with 404.
async fn pacing(fragments: &'static [(u64, &str)]) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![0; 1 << 16];
                let read = socket.read(&mut request).await?;
                if !request[..read].starts_with(b"POST /completions") {
                    let missing =
                        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                    return socket.write_all(missing).await;
                }
                let accepted = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                socket.write_all(accepted).await?;
                for (pause, text) in fragments {
                    tokio::time::sleep(std::time::Duration::from_millis(*pause)).await;
                    let event = serde_json::json!({ "choices": [{ "text": text }] });
                    socket
                        .write_all(format!("data: {event}\n\n").as_bytes())
                        .await?;
                }
                socket.write_all(b"data: [DONE]\n\n").await
            });
        }
    });
    Ok(url)
}

#[tokio::test]
async fn thinking_with_only_a_closing_tag_is_printed_as_it_arrives_and_stored_apart_and_timed()
-> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let deepseek = adamantine_core::preset::DEEPSEEK_REASONING_PRESET_ID;
    let config = format!("reasoning_preset = \"{deepseek}\"\n");
    std::fs::write(data.path().join("config.toml"), config)?;
    drop(Database::open(&data.path().join("data.db"), None)?);
    let url = pacing(&[
        (0, "\nA song"),
        (1100, " it is.\n</think>\n\n"),
        (0, "La la."),
    ])
    .await?;
    let mut command = plaintext_run(data.path());
    command
        .args(["--api-url", &url, "-m", "Sing"])
        .stdin(std::process::Stdio::null());

    let output = tokio::task::spawn_blocking(move || command.output()).await??;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "\nA song it is.\n</think>\n\nLa la.\n"
    );
    let db = Database::open_for_reading(&data.path().join("data.db"), None)?;
    let session = db.load_session(&db.list_sessions()?[0].id)?;
    let reply = session.tree.branch_path()[1].clone();
    assert_eq!(
        reply.content,
        "<think>\n\nA song it is.\n</think>\n\nLa la."
    );
    assert_eq!(reply.thought_seconds, Some(1));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_reply_that_cannot_be_written_out_is_not_saved() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;
    let (reader, writer) = std::io::pipe()?;
    drop(reader);
    let mut command = plaintext_run(data.path());
    command
        .args(["--api-url", &server.uri(), "-m", "hello"])
        .stdin(std::process::Stdio::null())
        .stdout(writer);

    let output = tokio::task::spawn_blocking(move || command.output()).await??;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the reply could not be written"),
        "{stderr}"
    );
    let db = Database::open_for_reading(&data.path().join("data.db"), None)?;
    assert!(db.list_sessions()?.is_empty());
    Ok(())
}

async fn check_unsaved_reply(body: &str, stdout: &[u8], error: &str) -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .expect(1)
        .mount(&server)
        .await;
    let mut command = plaintext_run(data.path());
    command.args(["--api-url", &server.uri(), "-m", "hello"]);
    let output = tokio::task::spawn_blocking(move || command.output()).await??;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains(error), "{stderr}");
    assert_eq!(output.stdout, stdout);
    let db = Database::open_for_reading(&data.path().join("data.db"), None)?;
    assert!(db.list_sessions()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_continued_session_fills_the_deleted_persona_name_without_its_description() {
    let data = tempfile::tempdir().unwrap();
    let mut db = Database::open(&data.path().join("data.db"), None).unwrap();
    let ada_lovelace_id = db
        .insert_character(&adamantine_core::character::CharacterCard {
            name: "Ada Lovelace".to_owned(),
            description: "{{char}} writes to {{user}}.".to_owned(),
            first_mes: "Greetings, {{user}}. I am {{char}}.".to_owned(),
            ..Default::default()
        })
        .unwrap();
    let charles_babbage_persona_id = db
        .insert_persona(&adamantine_core::persona::PersonaFile {
            name: "Charles Babbage".to_owned(),
            persona: "Builds engines.".to_owned(),
        })
        .unwrap();
    let session_id = adamantine_app::sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &ada_lovelace_id,
            persona: Some(&charles_babbage_persona_id),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();
    db.delete_persona(&charles_babbage_persona_id).unwrap();
    drop(db);

    let mut command = plaintext_run(data.path());
    command.args(["--continue", &session_id]);
    let (_, body) = send_one_message(command).await;
    let prompt = body["prompt"].as_str().unwrap();

    assert!(!prompt.contains("Builds engines."), "{prompt}");
    assert!(
        prompt.contains("Ada Lovelace writes to Charles Babbage."),
        "{prompt}"
    );
    assert!(
        prompt.contains("Greetings, Charles Babbage. I am Ada Lovelace."),
        "{prompt}"
    );
    assert!(
        !prompt.contains("{{char}}") && !prompt.contains("{{user}}"),
        "{prompt}"
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be observed"
)]
/// The prompt one `admc -m hello` run in the plaintext directory `data` sends, with `args`
/// added, and the id of the session the run stored.
async fn sent_prompt(data: &std::path::Path, args: &[&str]) -> (String, String) {
    let mut command = plaintext_run(data);
    command.args(args);
    let (stderr, body) = send_one_message(command).await;
    let session = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Session: "))
        .unwrap_or_else(|| panic!("the run names its session: {stderr}"))
        .to_owned();
    (body["prompt"].as_str().unwrap().to_owned(), session)
}

/// Stores a chat with the character Ada and, when `persona` is set, the persona Charles, and
/// returns its id.
fn chat_with_ada(data: &std::path::Path, persona: bool) -> anyhow::Result<String> {
    let mut db = Database::open(&data.join("data.db"), None)?;
    let ada = db.insert_character(&adamantine_core::character::CharacterCard {
        name: "Ada".to_owned(),
        ..Default::default()
    })?;
    db.insert_character(&adamantine_core::character::CharacterCard {
        name: "Bob".to_owned(),
        ..Default::default()
    })?;
    let charles = db.insert_persona(&adamantine_core::persona::PersonaFile {
        name: "Charles".to_owned(),
        persona: String::new(),
    })?;
    db.insert_persona(&adamantine_core::persona::PersonaFile {
        name: "Babbage".to_owned(),
        persona: String::new(),
    })?;
    adamantine_app::sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &ada,
            persona: persona.then_some(&charles),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .map_err(Into::into)
}

/// Runs `admc --continue <id> -m hello` with `flags` and returns its output, which fails before
/// any request is made.
fn continue_with_flags(
    data: &std::path::Path,
    id: &str,
    flags: &[&str],
) -> std::io::Result<std::process::Output> {
    plaintext_run(data)
        .args([
            "--continue",
            id,
            "-m",
            "hello",
            "--api-url",
            "http://127.0.0.1:9/v1",
        ])
        .args(flags)
        .output()
}

#[test]
fn a_continued_chat_refuses_the_flags_of_another_character_or_persona() {
    let data = tempfile::tempdir().unwrap();
    let id = chat_with_ada(data.path(), true).unwrap();

    for (flags, role, kept, requested) in [
        (
            &["-c", "Bob", "-p", "Charles"][..],
            "character",
            "\"Ada\"",
            "\"Bob\"",
        ),
        (
            &["-p", "Babbage"][..],
            "persona",
            "\"Charles\"",
            "\"Babbage\"",
        ),
    ] {
        let output = continue_with_flags(data.path(), &id, flags).unwrap();

        assert_eq!(output.status.code(), Some(2), "{flags:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        for expected in [&format!("keeps its {role}, {kept}"), requested] {
            assert!(stderr.contains(expected), "{flags:?}: {stderr}");
        }
    }
    let db = Database::open_for_reading(&data.path().join("data.db"), None).unwrap();
    assert_eq!(db.list_sessions().unwrap().len(), 1, "no session was added");
    assert_eq!(db.load_session(&id).unwrap().tree.node_count(), 0);
}

#[test]
fn a_deleted_persona_stays_locked_even_when_its_name_is_reused() {
    let data = tempfile::tempdir().unwrap();
    let id = chat_with_ada(data.path(), true).unwrap();
    let mut db = Database::open(&data.path().join("data.db"), None).unwrap();
    let original = db.load_session(&id).unwrap().persona.unwrap();
    db.delete_persona(&original).unwrap();
    db.insert_persona(&adamantine_core::persona::PersonaFile {
        name: "CHARLES".to_owned(),
        persona: String::new(),
    })
    .unwrap();
    drop(db);
    for name in ["Charles", "Babbage"] {
        let output = continue_with_flags(data.path(), &id, &["-p", name]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("deleted persona \"Charles\""), "{stderr}");
    }
}

#[test]
fn a_continued_chat_created_without_a_persona_refuses_one() {
    let data = tempfile::tempdir().unwrap();
    let id = chat_with_ada(data.path(), false).unwrap();

    let output = continue_with_flags(data.path(), &id, &["-p", "Charles"]).unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("keeps its persona, none"), "{stderr}");
    let db = Database::open_for_reading(&data.path().join("data.db"), None).unwrap();
    assert_eq!(db.load_session(&id).unwrap().persona, None);
}

#[tokio::test]
async fn a_continued_chat_accepts_the_flags_that_name_its_own_character_and_persona() {
    let data = tempfile::tempdir().unwrap();
    let id = chat_with_ada(data.path(), true).unwrap();

    let (_, session) = sent_prompt(
        data.path(),
        &["--continue", &id, "-c", "ADA", "-p", "charles"],
    )
    .await;

    assert_eq!(session, id, "the chat went on in place");
    let db = Database::open_for_reading(&data.path().join("data.db"), None).unwrap();
    assert_eq!(db.list_sessions().unwrap().len(), 1, "no session was added");
    let stored = db.load_session(&id).unwrap();
    assert_eq!(
        stored.persona,
        Some(db.find_persona("Charles").unwrap().unwrap().0)
    );
    assert_eq!(
        stored.character(),
        Some(&db.find_character("Ada").unwrap().unwrap().0)
    );
}

#[tokio::test]
async fn a_plain_session_without_a_persona_sends_its_linked_prompt_as_before() {
    let data = tempfile::tempdir().unwrap();
    let db = Database::open(&data.path().join("data.db"), None).unwrap();
    db.update_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "Be brief.")
        .unwrap();
    drop(db);

    let (prompt, session) = sent_prompt(data.path(), &[]).await;

    assert_eq!(prompt, "[INST]Be brief.\n\nhello[/INST]");
    let db = Database::open_for_reading(&data.path().join("data.db"), None).unwrap();
    assert_eq!(
        db.session_system_prompt(&session).unwrap().id,
        ASSISTANT_SYSTEM_PROMPT_ID
    );
}

#[tokio::test]
async fn a_persona_given_without_a_character_reaches_the_plain_session_prompt() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let db = Database::open(&db_path, None).unwrap();
    db.update_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "Be brief.")
        .unwrap();
    let charles_persona_id = db
        .insert_persona(&adamantine_core::persona::PersonaFile {
            name: "Charles".to_owned(),
            persona: "Charles builds engines.".to_owned(),
        })
        .unwrap();
    drop(db);

    let (prompt, session) = sent_prompt(data.path(), &["-p", "Charles"]).await;

    assert_eq!(
        prompt,
        "[INST]Be brief.\nCharles builds engines.\n\nhello[/INST]"
    );
    let db = Database::open_for_reading(&db_path, None).unwrap();
    assert_eq!(
        db.load_session(&session).unwrap().persona,
        Some(charles_persona_id)
    );
}

#[tokio::test]
async fn a_run_note_at_the_cards_depth_follows_the_card_note_and_preserves_the_saved_note() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let mut db = Database::open(&db_path, None).unwrap();
    let mut card = common::simple_character("Ada", "Counts numbers.");
    card.author_note = Some(AuthorNote {
        text: "Card note.".to_owned(),
        depth: 1,
    });
    let ada_id = db.insert_character(&card).unwrap();
    let saved_note = AuthorNote {
        text: "Saved note.".to_owned(),
        depth: 0,
    };
    let mut session = Session {
        characters: vec![CharacterAttachment::new(ada_id.clone())],
        author_note: Some(saved_note.clone()),
        ..Session::default()
    };
    session
        .tree
        .push(None, Message::new(Role::Assistant, "Welcome.".to_owned()));
    db.insert_session("existing", &session, None).unwrap();
    drop(db);

    let (prompt, _) = sent_prompt(
        data.path(),
        &[
            "--continue",
            "existing",
            "-t",
            "ChatML",
            "--note",
            "Run note.",
            "--note-depth",
            "1",
        ],
    )
    .await;

    assert!(
        prompt.ends_with(
            "<|im_start|>assistant\nWelcome.<|im_end|>\n\
             <|im_start|>system\nCard note.<|im_end|>\n\
             <|im_start|>system\nRun note.<|im_end|>\n\
             <|im_start|>user\nhello<|im_end|>\n<|im_start|>assistant\n"
        ),
        "{prompt}"
    );
    assert!(!prompt.contains("Saved note."), "{prompt}");
    let db = Database::open_for_reading(&db_path, None).unwrap();
    assert_eq!(
        db.load_session("existing").unwrap().author_note,
        Some(saved_note)
    );
}

#[tokio::test]
async fn a_stored_session_note_at_the_cards_depth_follows_the_card_note() {
    let data = tempfile::tempdir().unwrap();
    let mut db = Database::open(&data.path().join("data.db"), None).unwrap();
    let mut card = common::simple_character("Ada", "Counts numbers.");
    card.author_note = Some(AuthorNote {
        text: "Card note.".to_owned(),
        depth: 1,
    });
    let ada_id = db.insert_character(&card).unwrap();
    let mut session = Session {
        characters: vec![CharacterAttachment::new(ada_id.clone())],
        author_note: Some(AuthorNote {
            text: "Saved note.".to_owned(),
            depth: 1,
        }),
        ..Session::default()
    };
    session
        .tree
        .push(None, Message::new(Role::Assistant, "Welcome.".to_owned()));
    db.insert_session("existing", &session, None).unwrap();
    drop(db);

    let (prompt, _) = sent_prompt(data.path(), &["--continue", "existing", "-t", "ChatML"]).await;

    assert!(
        prompt.ends_with(
            "<|im_start|>assistant\nWelcome.<|im_end|>\n\
             <|im_start|>system\nCard note.<|im_end|>\n\
             <|im_start|>system\nSaved note.<|im_end|>\n\
             <|im_start|>user\nhello<|im_end|>\n<|im_start|>assistant\n"
        ),
        "{prompt}"
    );
}

#[tokio::test]
async fn note_top_pins_the_run_note_below_the_system_prompt_without_saving_it() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let mut db = Database::open(&db_path, None).unwrap();
    db.update_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "Be brief.")
        .unwrap();
    let mut existing = Session::default();
    existing
        .tree
        .push(None, Message::new(Role::Assistant, "Welcome.".to_owned()));
    db.insert_session("existing", &existing, None).unwrap();
    drop(db);

    let (prompt, session) = sent_prompt(
        data.path(),
        &[
            "--continue",
            "existing",
            "-t",
            "ChatML",
            "--note",
            "Run note.",
            "--note-depth",
            "1",
            "--note-top",
        ],
    )
    .await;

    assert_eq!(
        prompt,
        "<|im_start|>system\nBe brief.<|im_end|>\n\
         <|im_start|>system\nRun note.<|im_end|>\n\
         <|im_start|>assistant\nWelcome.<|im_end|>\n\
         <|im_start|>user\nhello<|im_end|>\n<|im_start|>assistant\n"
    );
    let db = Database::open_for_reading(&db_path, None).unwrap();
    assert_eq!(db.load_session(&session).unwrap().author_note, None);
}

#[tokio::test]
async fn empty_and_whitespace_only_run_notes_clear_the_note_for_one_turn() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let mut db = Database::open(&db_path, None).unwrap();
    db.update_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "Be brief.")
        .unwrap();
    let saved_note = AuthorNote {
        text: "Saved note.".to_owned(),
        depth: 1,
    };
    let session = Session {
        author_note: Some(saved_note.clone()),
        ..Session::default()
    };
    for id in ["empty", "whitespace"] {
        db.insert_session(id, &session, None).unwrap();
    }
    drop(db);

    for (id, note) in [("empty", ""), ("whitespace", " \t\n")] {
        let (prompt, _) = sent_prompt(data.path(), &["--continue", id, "--note", note]).await;
        assert_eq!(prompt, "[INST]Be brief.\n\nhello[/INST]");
        let db = Database::open_for_reading(&db_path, None).unwrap();
        assert_eq!(
            db.load_session(id).unwrap().author_note,
            Some(saved_note.clone())
        );
    }
}

#[tokio::test]
async fn a_run_system_prompt_wins_over_the_card_and_preserves_the_linked_prompt() {
    let data = tempfile::tempdir().unwrap();
    let db_path = data.path().join("data.db");
    let mut db = Database::open(&db_path, None).unwrap();
    let mut card = common::simple_character("Ada", "Counts numbers.");
    card.system_prompt = "{{original}} Stay Ada.".to_owned();
    let ada_id = db.insert_character(&card).unwrap();
    let session = Session {
        characters: vec![CharacterAttachment::new(ada_id.clone())],
        ..Session::default()
    };
    db.insert_session("existing", &session, None).unwrap();
    let linked = uuid::Uuid::new_v4();
    db.insert_system_prompt(linked, "Instructions", "Linked prompt.")
        .unwrap();
    db.set_session_system_prompt("existing", linked).unwrap();
    let stored_prompts = db.list_system_prompts().unwrap();
    drop(db);

    let (prompt, _) = sent_prompt(
        data.path(),
        &["--continue", "existing", "--system-prompt", "Run prompt."],
    )
    .await;

    assert_eq!(
        prompt,
        "[INST]Run prompt.\nYou are Ada.\nCounts numbers.\n\nhello[/INST]"
    );
    let db = Database::open_for_reading(&db_path, None).unwrap();
    assert_eq!(db.session_system_prompt("existing").unwrap().id, linked);
    assert_eq!(db.list_system_prompts().unwrap(), stored_prompts);
}

#[cfg(unix)]
#[tokio::test]
async fn a_character_session_links_roleplay_and_renders_the_card_at_every_turn() {
    let data = tempfile::tempdir().unwrap();
    let db = Database::open(&data.path().join("data.db"), None).unwrap();
    db.update_system_prompt(ROLEPLAY_SYSTEM_PROMPT_ID, "Roleplay", "Be vivid.")
        .unwrap();
    db.insert_character(&adamantine_core::character::CharacterCard {
        name: "Ada".to_owned(),
        description: "Counts numbers.".to_owned(),
        system_prompt: "{{original}} Stay {{char}}.".to_owned(),
        ..Default::default()
    })
    .unwrap();
    db.insert_persona(&adamantine_core::persona::PersonaFile {
        name: "Charles".to_owned(),
        persona: "{{user}} builds engines.".to_owned(),
    })
    .unwrap();
    drop(db);

    let (first, session) = sent_prompt(data.path(), &["-c", "ada", "-p", "charles"]).await;
    let editor = common::executable_script(
        data.path(),
        "editor",
        r#"sed -e 's/Counts numbers/Writes programs/' -e 's/{{original}} Stay/Only/' "$1" > "$1.tmp" && mv "$1.tmp" "$1""#,
    );
    let edited = plaintext_run(data.path())
        .args(["edit", "character", "ada"])
        .env("EDITOR", &editor)
        .output()
        .unwrap();
    assert!(
        edited.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&edited.stderr)
    );
    let (next, _) = sent_prompt(data.path(), &["--continue", &session]).await;

    assert_eq!(
        first,
        "[INST]Be vivid. Stay Ada.\nYou are Ada.\nCounts numbers.\nCharles builds engines.\n\n\
         hello[/INST]"
    );
    assert!(
        next.starts_with(
            "[INST]Only Ada.\nYou are Ada.\nWrites programs.\nCharles builds engines.\n\n\
             hello[/INST]"
        ),
        "{next}"
    );
    let db = Database::open_for_reading(&data.path().join("data.db"), None).unwrap();
    assert_eq!(
        db.session_system_prompt(&session).unwrap().id,
        ROLEPLAY_SYSTEM_PROMPT_ID
    );
}

#[cfg(unix)]
#[test]
fn the_tls_warning_comes_before_the_passkey_is_asked_for() {
    let dir = common::temp_dir();
    let (opened, _) = adamantine_app::data_dir::set_up_passkey(
        dir.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    drop(opened);
    std::fs::write(dir.path().join("config.toml"), "tls_skip_verify = true\n").unwrap();
    let tools = common::temp_dir();
    let askpass = common::askpass_script(tools.path(), "exit 1");

    let output = std::process::Command::new(common::client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["-m", "hello", "--api-url", "http://127.0.0.1:9/v1"])
        .env_remove("ADAMANTINE_PASSKEY")
        .env("ADAMANTINE_ASKPASS", askpass)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    let warning = stderr
        .find("Warning: TLS certificate verification is disabled.")
        .unwrap_or_else(|| panic!("no TLS warning: {stderr}"));
    let failure = stderr
        .find("askpass")
        .unwrap_or_else(|| panic!("no askpass failure: {stderr}"));
    assert!(warning < failure, "{stderr}");
}

#[tokio::test]
async fn a_message_to_a_locked_directory_is_answered_and_not_saved() {
    let data = tempfile::tempdir().unwrap();
    let (opened, keys) = adamantine_app::data_dir::set_up_passkey(
        data.path(),
        zeroize::Zeroizing::new("test-passkey".to_owned()),
    )
    .unwrap();
    drop(opened);

    let mut command = std::process::Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data.path())
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS");
    let (stderr, _) = send_one_message(command).await;

    assert!(!stderr.contains("Session: "), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "Warning: the session was not saved because no passkey for the encrypted database \
             was given."
        ),
        "stderr: {stderr}"
    );
    let db = Database::open_for_reading(&data.path().join("data.db"), Some(keys.db_key())).unwrap();
    assert_eq!(db.list_sessions().unwrap().len(), 0);
}
