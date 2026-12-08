//! The conversation export entry point against a real temporary database: what each format
//! renders from a Session's Branch path, the name the save dialog suggests, and the refusals.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::collections::BTreeSet;

use adamantine_app::conversation_export::{
    ConversationExportError, ExportFormat, RangeEnd, export_conversation,
};
use adamantine_app::export_file::{ExportFile, WriteMode};
use adamantine_app::regex_rules;
use adamantine_core::config::Config;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::preset::{
    DEEPSEEK_REASONING_PRESET_ID, InstructPreset, RAW_INSTRUCT_PRESET_ID,
};
use adamantine_core::regex_rules::{RegexRule, Scope, Target};
use adamantine_core::session::{Message, NodeId, Role, Session, generate_session_id};
use adamantine_storage::db::Database;
use tempfile::TempDir;

const SENT_AT: &str = "2026-03-01T10:00:00Z";
const ANSWERED_AT: &str = "2026-03-01T10:01:00Z";

fn database() -> (TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    (dir, db)
}

fn message(role: Role, content: &str, timestamp: &str) -> Message {
    Message {
        timestamp: timestamp.to_owned(),
        ..Message::new(role, content.to_owned())
    }
}

/// Stores `messages` one under the other as a session named `name`, and returns its id.
fn store(db: &mut Database, name: &str, model: Option<&str>, messages: &[Message]) -> String {
    let mut session = Session {
        model: model.map(str::to_owned),
        ..Session::default()
    };
    let mut parent = None;
    for message in messages {
        parent = Some(session.tree.push(parent, message.clone()));
    }
    let id = generate_session_id();
    db.insert_session_as(&id, &session, name).unwrap();
    id
}

/// "Hello" and its answer "Hi there", with an earlier answer left on another branch.
fn greeting(db: &mut Database) -> String {
    let mut session = Session::default();
    let hello = session
        .tree
        .push(None, message(Role::User, "Hello", SENT_AT));
    session.tree.push(
        Some(hello),
        message(Role::Assistant, "Abandoned", ANSWERED_AT),
    );
    session.tree.push(
        Some(hello),
        message(Role::Assistant, "Hi there", ANSWERED_AT),
    );
    let id = generate_session_id();
    db.insert_session_as(&id, &session, "Greeting").unwrap();
    id
}

fn export(
    db: &Database,
    config: &Config,
    id: &str,
    format: ExportFormat,
    loaded_model: Option<&str>,
) -> ExportFile {
    export_conversation(db, config, id, RangeEnd::Head, format, loaded_model).unwrap()
}

fn text(file: &ExportFile) -> String {
    String::from_utf8(file.contents.clone()).unwrap()
}

/// The `mes` of each message line of a JSONL export, after its header line.
fn jsonl_messages(file: &ExportFile) -> Vec<String> {
    text(file)
        .lines()
        .skip(1)
        .map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            entry["mes"].as_str().unwrap().to_owned()
        })
        .collect()
}

fn export_rule(pattern: &str, replacement: &str, targets: &[Target]) -> RegexRule {
    RegexRule {
        name: format!("{pattern} to {replacement}"),
        pattern: pattern.to_owned(),
        replacement: replacement.to_owned(),
        scopes: BTreeSet::from([Scope::Export]),
        targets: targets.iter().copied().collect(),
        enabled: true,
    }
}

#[test]
fn markdown_renders_the_branch_path_to_the_head() {
    let (_dir, mut db) = database();
    let id = greeting(&mut db);

    let file = export(&db, &Config::default(), &id, ExportFormat::Markdown, None);

    let markdown = text(&file);
    assert!(markdown.starts_with("# Conversation\n"), "{markdown}");
    assert!(
        markdown.contains(&format!("## User · {SENT_AT}\n\nHello\n")),
        "{markdown}"
    );
    assert!(
        markdown.contains(&format!("## Assistant · {ANSWERED_AT}\n\nHi there\n")),
        "{markdown}"
    );
    assert!(markdown.contains("- **Messages:** 2"), "{markdown}");
    assert!(!markdown.contains("Abandoned"), "{markdown}");
    assert_eq!(file.mode, WriteMode::OwnerOnly);
}

#[test]
fn html_renders_the_branch_path_to_the_head() {
    let (_dir, mut db) = database();
    let id = greeting(&mut db);

    let file = export(&db, &Config::default(), &id, ExportFormat::Html, None);

    let html = text(&file);
    assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
    assert!(
        html.contains("Hello") && html.contains("Hi there"),
        "{html}"
    );
    assert!(!html.contains("Abandoned"), "{html}");
    assert_eq!(file.mode, WriteMode::OwnerOnly);
}

#[test]
fn jsonl_renders_the_branch_path_to_the_head() {
    let (_dir, mut db) = database();
    let id = greeting(&mut db);

    let file = export(&db, &Config::default(), &id, ExportFormat::Jsonl, None);

    assert_eq!(jsonl_messages(&file), ["Hello", "Hi there"]);
    assert_eq!(file.mode, WriteMode::OwnerOnly);
}

#[test]
fn a_session_with_no_message_is_refused() {
    let (_dir, mut db) = database();
    let id = store(&mut db, "Empty", None, &[]);

    let refused = export_conversation(
        &db,
        &Config::default(),
        &id,
        RangeEnd::Head,
        ExportFormat::Html,
        None,
    );

    assert!(
        matches!(&refused, Err(ConversationExportError::EmptyBranchPath { id: refused_id }) if *refused_id == id),
        "{refused:?}"
    );
}

#[test]
fn export_rules_rewrite_the_roles_they_target_and_never_a_file_snapshot() {
    let (_dir, mut db) = database();
    regex_rules::create(
        &db,
        &export_rule("secret", "[redacted]", &[Target::Assistant, Target::System]),
    )
    .unwrap();
    let display_only = RegexRule {
        scopes: BTreeSet::from([Scope::Display]),
        ..export_rule("Hi", "Bye", &[Target::Assistant])
    };
    regex_rules::create(&db, &display_only).unwrap();
    let snapshot = build_snapshot_body("notes.txt", "the secret recipe");
    let id = store(
        &mut db,
        "Rules",
        None,
        &[
            message(Role::System, &snapshot, SENT_AT),
            message(Role::User, "my secret", SENT_AT),
            message(Role::Assistant, "Hi, your secret is safe", ANSWERED_AT),
            message(Role::System, "a secret note", ANSWERED_AT),
        ],
    );

    let file = export(&db, &Config::default(), &id, ExportFormat::Jsonl, None);

    assert_eq!(
        jsonl_messages(&file),
        [
            snapshot.as_str(),
            "my secret",
            "Hi, your [redacted] is safe",
            "a [redacted] note",
        ]
    );
}

#[test]
fn the_model_is_the_sessions_own_then_the_loaded_one_for_the_open_session() {
    let (_dir, mut db) = database();
    let hello = [message(Role::User, "Hello", SENT_AT)];
    let stored = store(&mut db, "Stored", Some("stored-model"), &hello);
    let unstored = store(&mut db, "Unstored", None, &hello);
    let model_line = |id: &str, loaded: Option<&str>| {
        text(&export(
            &db,
            &Config::default(),
            id,
            ExportFormat::Markdown,
            loaded,
        ))
        .lines()
        .find(|line| line.starts_with("- **Model:**"))
        .map(str::to_owned)
    };

    assert_eq!(
        model_line(&stored, Some("loaded-model")).as_deref(),
        Some("- **Model:** stored-model")
    );
    assert_eq!(
        model_line(&unstored, Some("loaded-model")).as_deref(),
        Some("- **Model:** loaded-model"),
        "the open session takes the loaded model"
    );
    assert_eq!(
        model_line(&unstored, None),
        None,
        "a session that is not open has no model"
    );
}

#[test]
fn the_template_and_reasoning_are_the_active_global_presets() {
    let (_dir, mut db) = database();
    let id = store(
        &mut db,
        "Thinking",
        None,
        &[
            message(Role::User, "Why?", SENT_AT),
            message(
                Role::Assistant,
                "<think>pondering</think>Because.",
                ANSWERED_AT,
            ),
        ],
    );
    let config = Config {
        instruct_preset: Some(RAW_INSTRUCT_PRESET_ID.to_string()),
        reasoning_preset: Some(DEEPSEEK_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    };

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));

    assert!(
        markdown.contains(&format!("- **Template:** {}", InstructPreset::raw().name)),
        "{markdown}"
    );
    assert!(
        markdown.contains("<details>\n<summary>Thought for a moment</summary>\n\npondering\n\n</details>\n\nBecause."),
        "{markdown}"
    );
}

#[test]
fn the_suggested_name_is_the_title_made_safe_with_the_formats_extension() {
    let (_dir, mut db) = database();
    let hello = [message(Role::User, "Hello", SENT_AT)];
    let tea = store(&mut db, "Tea / Biscuits", None, &hello);
    let dots = store(&mut db, "..", None, &hello);
    let suggested = |id: &str, format| export(&db, &Config::default(), id, format, None).file_name;

    assert_eq!(suggested(&tea, ExportFormat::Html), "Tea _ Biscuits.html");
    assert_eq!(suggested(&tea, ExportFormat::Markdown), "Tea _ Biscuits.md");
    assert_eq!(suggested(&tea, ExportFormat::Jsonl), "Tea _ Biscuits.jsonl");
    assert_eq!(suggested(&dots, ExportFormat::Markdown), "Conversation.md");
}

#[test]
fn each_format_has_its_menu_label_and_extension() {
    let shown: Vec<(&str, &str)> = ExportFormat::ALL
        .iter()
        .map(|format| (format.label(), format.extension()))
        .collect();

    assert_eq!(
        shown,
        [("HTML", "html"), ("Markdown", "md"), ("JSONL", "jsonl")]
    );
}

/// "Hello", its answer "Hi there" and a follow-up, with an earlier answer "Abandoned" on another
/// branch. Returns the id and the nodes of "Abandoned" and "Hi there".
fn two_answers(db: &mut Database) -> (String, NodeId, NodeId) {
    let mut session = Session::default();
    let hello = session
        .tree
        .push(None, message(Role::User, "Hello", SENT_AT));
    let abandoned = session.tree.push(
        Some(hello),
        message(Role::Assistant, "Abandoned", ANSWERED_AT),
    );
    let answer = session.tree.push(
        Some(hello),
        message(Role::Assistant, "Hi there", ANSWERED_AT),
    );
    session
        .tree
        .push(Some(answer), message(Role::User, "Thanks", ANSWERED_AT));
    let id = generate_session_id();
    db.insert_session_as(&id, &session, "Two answers").unwrap();
    (id, abandoned, answer)
}

#[test]
fn a_range_ending_at_a_message_stops_there() {
    let (_dir, mut db) = database();
    let (id, _, answer) = two_answers(&mut db);

    let file = export_conversation(
        &db,
        &Config::default(),
        &id,
        RangeEnd::Message(answer),
        ExportFormat::Jsonl,
        None,
    )
    .unwrap();

    assert_eq!(jsonl_messages(&file), ["Hello", "Hi there"]);
}

#[test]
fn a_range_ending_on_a_branch_that_is_not_active_exports_that_branch() {
    let (_dir, mut db) = database();
    let (id, abandoned, _) = two_answers(&mut db);

    let file = export_conversation(
        &db,
        &Config::default(),
        &id,
        RangeEnd::Message(abandoned),
        ExportFormat::Jsonl,
        None,
    )
    .unwrap();

    assert_eq!(jsonl_messages(&file), ["Hello", "Abandoned"]);
}

#[test]
fn a_range_ending_at_a_message_the_session_lacks_is_refused() {
    let (_dir, mut db) = database();
    let (id, _, _) = two_answers(&mut db);
    let missing: NodeId = 100;

    let refused = export_conversation(
        &db,
        &Config::default(),
        &id,
        RangeEnd::Message(missing),
        ExportFormat::Html,
        None,
    );

    assert!(
        matches!(&refused, Err(ConversationExportError::MessageNotFound { session_id, node_id }) if *session_id == id && *node_id == missing),
        "{refused:?}"
    );
}
