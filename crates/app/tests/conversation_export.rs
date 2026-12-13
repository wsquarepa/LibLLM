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
use adamantine_core::character::CharacterCard;
use adamantine_core::character::CharacterId;
use adamantine_core::config::Config;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{
    DEEPSEEK_REASONING_PRESET_ID, InstructPreset, RAW_INSTRUCT_PRESET_ID,
};
use adamantine_core::regex_rules::{RegexRule, Scope, Target};
use adamantine_core::session::{Message, NodeId, Role, Session, generate_session_id};
use adamantine_core::worldinfo::WorldBook;
use adamantine_storage::db::Database;
use tempfile::TempDir;
use uuid::Uuid;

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

/// Stores `session` as one the user named `name`, and returns its id.
fn insert_named(db: &mut Database, session: &Session, name: &str) -> String {
    let id = generate_session_id();
    db.insert_session(&id, session, None).unwrap();
    db.rename_session(&id, name).unwrap();
    id
}

/// Stores `messages` one under the other as a session named `name`, and returns its id.
fn store(db: &mut Database, name: &str, model: Option<&str>, messages: &[Message]) -> String {
    store_nodes(db, name, model, messages).0
}

/// [`store`], also returning the node of each of `messages`, in order.
fn store_nodes(
    db: &mut Database,
    name: &str,
    model: Option<&str>,
    messages: &[Message],
) -> (String, Vec<NodeId>) {
    let mut session = Session {
        model: model.map(str::to_owned),
        ..Session::default()
    };
    let mut nodes = Vec::with_capacity(messages.len());
    for message in messages {
        nodes.push(session.tree.push(nodes.last().copied(), message.clone()));
    }
    let id = insert_named(db, &session, name);
    (id, nodes)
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
    insert_named(db, &session, "Greeting")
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
    let id = insert_named(db, &session, "Two answers");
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

fn card(name: &str) -> CharacterCard {
    CharacterCard {
        name: name.to_owned(),
        ..CharacterCard::default()
    }
}

fn persona(name: &str) -> PersonaFile {
    PersonaFile {
        name: name.to_owned(),
        persona: String::new(),
    }
}

/// A user message and a reply that both name `{{char}}` and `{{user}}`, then a System message.
fn placeholders() -> [Message; 3] {
    [
        message(Role::User, "Hi {{char}}, I am {{user}}", SENT_AT),
        message(
            Role::Assistant,
            "Hello {{user}}, I am {{char}}",
            ANSWERED_AT,
        ),
        message(Role::System, "{{char}} rests", ANSWERED_AT),
    ]
}

/// Stores `session` holding `messages` one under the other as "Named", and returns its id.
fn store_session(db: &mut Database, mut session: Session, messages: &[Message]) -> String {
    let mut parent = None;
    for message in messages {
        parent = Some(session.tree.push(parent, message.clone()));
    }
    insert_named(db, &session, "Named")
}

/// The `name` of each message line of a JSONL export, after its header line.
fn jsonl_names(file: &ExportFile) -> Vec<String> {
    text(file)
        .lines()
        .skip(1)
        .map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            entry["name"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[test]
fn a_card_session_names_its_persona_and_character_and_fills_their_placeholders() {
    let (_dir, mut db) = database();
    let session = Session {
        characters: vec![CharacterAttachment::new(
            db.insert_character(&card("Ada")).unwrap(),
        )],
        persona: Some(db.insert_persona(&persona("Ben")).unwrap()),
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let html = text(&export(&db, &config, &id, ExportFormat::Html, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    assert!(markdown.starts_with("# Ben & Ada\n"), "{markdown}");
    assert!(markdown.contains("- **Character:** Ada\n"), "{markdown}");
    assert!(markdown.contains("- **Persona:** Ben\n"), "{markdown}");
    assert!(
        markdown.contains(&format!("## Ben · {SENT_AT}\n\nHi Ada, I am Ben\n")),
        "{markdown}"
    );
    assert!(
        markdown.contains(&format!("## Ada · {ANSWERED_AT}\n\nHello Ben, I am Ada\n")),
        "{markdown}"
    );
    assert!(
        markdown.contains(&format!("## System · {ANSWERED_AT}\n\nAda rests\n")),
        "{markdown}"
    );
    assert!(html.contains("<div class=\"speaker\">Ben</div>"), "{html}");
    assert!(html.contains("<div class=\"speaker\">Ada</div>"), "{html}");
    assert!(html.contains("Hello Ben, I am Ada"), "{html}");
    assert_eq!(jsonl_names(&jsonl), ["Ben", "Ada", "System"]);
    assert_eq!(
        jsonl_messages(&jsonl),
        ["Hi Ada, I am Ben", "Hello Ben, I am Ada", "Ada rests"]
    );
}

#[test]
fn a_session_without_a_card_keeps_its_placeholders_raw_under_neutral_labels() {
    let (_dir, mut db) = database();
    let session = Session {
        persona: Some(db.insert_persona(&persona("Ben")).unwrap()),
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let html = text(&export(&db, &config, &id, ExportFormat::Html, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    assert!(markdown.starts_with("# Ben & Assistant\n"), "{markdown}");
    assert!(!markdown.contains("- **Character:**"), "{markdown}");
    assert!(
        markdown.contains(&format!(
            "## Ben · {SENT_AT}\n\nHi {{{{char}}}}, I am {{{{user}}}}\n"
        )),
        "{markdown}"
    );
    assert!(
        markdown.contains(&format!(
            "## Assistant · {ANSWERED_AT}\n\nHello {{{{user}}}}, I am {{{{char}}}}\n"
        )),
        "{markdown}"
    );
    assert!(html.contains("Hello {{user}}, I am {{char}}"), "{html}");
    assert_eq!(jsonl_names(&jsonl), ["Ben", "Assistant", "System"]);
    assert_eq!(
        jsonl_messages(&jsonl),
        [
            "Hi {{char}}, I am {{user}}",
            "Hello {{user}}, I am {{char}}",
            "{{char}} rests"
        ]
    );
}

#[test]
fn a_session_with_neither_card_nor_persona_is_a_conversation() {
    let (_dir, mut db) = database();
    let id = store_session(&mut db, Session::default(), &placeholders());

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    assert!(markdown.starts_with("# Conversation\n"), "{markdown}");
    assert!(!markdown.contains("- **Persona:**"), "{markdown}");
    assert!(
        markdown.contains(&format!(
            "## User · {SENT_AT}\n\nHi {{{{char}}}}, I am {{{{user}}}}\n"
        )),
        "{markdown}"
    );
}

#[test]
fn a_card_without_a_persona_fills_user_as_user() {
    let (_dir, mut db) = database();
    let session = Session {
        characters: vec![CharacterAttachment::new(
            db.insert_character(&card("Ada")).unwrap(),
        )],
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    assert!(markdown.starts_with("# User & Ada\n"), "{markdown}");
    assert!(!markdown.contains("- **Persona:**"), "{markdown}");
    assert!(
        markdown.contains(&format!("## User · {SENT_AT}\n\nHi Ada, I am User\n")),
        "{markdown}"
    );
    assert_eq!(jsonl_names(&jsonl), ["User", "Ada", "System"]);
    assert_eq!(
        jsonl_messages(&jsonl),
        ["Hi Ada, I am User", "Hello User, I am Ada", "Ada rests"]
    );
}

fn worldbook(db: &Database, name: &str) -> Uuid {
    db.insert_worldbook(&WorldBook {
        name: name.to_owned(),
        entries: Vec::new(),
    })
    .unwrap()
}

/// The value of the Markdown metadata field `label`, if the export has it.
fn markdown_field(markdown: &str, label: &str) -> Option<String> {
    let prefix = format!("- **{label}:** ");
    markdown
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(str::to_owned)
}

#[test]
fn renamed_references_are_exported_under_their_current_names() {
    let (_dir, mut db) = database();
    let ada = db.insert_character(&card("Ada")).unwrap();
    let ben = db.insert_persona(&persona("Ben")).unwrap();
    let lore = worldbook(&db, "Lore");
    let session = Session {
        characters: vec![CharacterAttachment::new(ada.clone())],
        persona: Some(ben.clone()),
        worldbooks: vec![lore],
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    db.update_character(&ada, &card("Adele")).unwrap();
    db.update_persona(&ben, &persona("Benedict"), None).unwrap();
    db.rename_worldbook(lore, "Legends").unwrap();

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    assert!(markdown.starts_with("# Benedict & Adele\n"), "{markdown}");
    assert_eq!(
        markdown_field(&markdown, "Character").as_deref(),
        Some("Adele")
    );
    assert_eq!(
        markdown_field(&markdown, "Persona").as_deref(),
        Some("Benedict")
    );
    assert_eq!(
        markdown_field(&markdown, "Worldbooks").as_deref(),
        Some("Legends")
    );
    assert!(
        markdown.contains(&format!(
            "## Adele · {ANSWERED_AT}\n\nHello Benedict, I am Adele\n"
        )),
        "{markdown}"
    );
}

#[test]
fn the_world_books_are_the_global_ones_then_the_sessions_own_each_once() {
    let (_dir, mut db) = database();
    let maps = worldbook(&db, "Maps");
    let dragons = worldbook(&db, "Dragons");
    let lore = worldbook(&db, "Lore");
    worldbook(&db, "Unused");
    let session = Session {
        worldbooks: vec![lore, maps],
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    let config = Config {
        worldbooks: vec![dragons.to_string(), maps.to_string()],
        ..Config::default()
    };

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));

    assert_eq!(
        markdown_field(&markdown, "Worldbooks").as_deref(),
        Some("Dragons, Maps, Lore")
    );
}

#[test]
fn deleted_references_are_left_out_of_the_metadata() {
    let (_dir, mut db) = database();
    let ada = db.insert_character(&card("Ada")).unwrap();
    let ben = db.insert_persona(&persona("Ben")).unwrap();
    let lore = worldbook(&db, "Lore");
    let gone = worldbook(&db, "Gone");
    let session = Session {
        characters: vec![CharacterAttachment::new(ada.clone())],
        persona: Some(ben.clone()),
        worldbooks: vec![gone],
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    db.delete_character(&ada).unwrap();
    db.delete_persona(&ben).unwrap();
    db.delete_worldbook(gone).unwrap();
    db.delete_worldbook(lore).unwrap();
    let config = Config {
        worldbooks: vec![lore.to_string()],
        ..Config::default()
    };

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    assert!(markdown.starts_with("# Conversation\n"), "{markdown}");
    for label in ["Character", "Persona", "Worldbooks"] {
        assert_eq!(markdown_field(&markdown, label), None, "{markdown}");
    }
    assert_eq!(
        jsonl_names(&jsonl),
        ["User", "Ada", "System"],
        "a deleted character's reply keeps the name the chat shows it under"
    );
    assert_eq!(
        jsonl_messages(&jsonl),
        [
            "Hi {{char}}, I am {{user}}",
            "Hello {{user}}, I am {{char}}",
            "{{char}} rests"
        ],
        "the chat leaves a deleted character's placeholders raw"
    );
}

#[test]
fn a_failed_read_of_a_name_fails_the_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let mut db = Database::open(&path, None).unwrap();
    let session = Session {
        characters: vec![CharacterAttachment::new(
            db.insert_character(&card("Ada")).unwrap(),
        )],
        persona: Some(db.insert_persona(&persona("Ben")).unwrap()),
        ..Session::default()
    };
    let id = store_session(&mut db, session, &placeholders());
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE personas RENAME TO personas_unreadable")
        .unwrap();

    let failed = export_conversation(
        &db,
        &Config::default(),
        &id,
        RangeEnd::Head,
        ExportFormat::Markdown,
        None,
    );

    assert!(
        matches!(failed, Err(ConversationExportError::Storage(_))),
        "{failed:?}"
    );
}

const FIRST_FILE_AT: &str = "2026-03-01T09:58:00Z";
const SECOND_FILE_AT: &str = "2026-03-01T09:59:00Z";

/// A "notes.txt" of 1536 bytes and a "todo.md" of 13 bytes, each above the user message that
/// follows, then an answer.
fn attached(db: &mut Database) -> (String, [String; 2]) {
    let notes = build_snapshot_body("notes.txt", &"n".repeat(1536));
    let todo = build_snapshot_body("todo.md", "buy {{user}}!");
    let id = store(
        db,
        "Attached",
        None,
        &[
            message(Role::System, &notes, FIRST_FILE_AT),
            message(Role::System, &todo, SECOND_FILE_AT),
            message(Role::User, "see files", SENT_AT),
            message(Role::Assistant, "ok", ANSWERED_AT),
        ],
    );
    (id, [notes, todo])
}

#[test]
fn markdown_lists_each_attached_file_under_its_user_message_in_the_chips_size_format() {
    let (_dir, mut db) = database();
    let (id, [_, todo]) = attached(&mut db);

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    assert!(
        markdown.contains(&format!(
            "## User · {SENT_AT}\n\nsee files\n\n*Attached: notes.txt (1.5 KB)*\n*Attached: todo.md (13 B)*\n\n---"
        )),
        "{markdown}"
    );
    assert!(!markdown.contains("<<<FILE"), "{markdown}");
    assert!(!markdown.contains(&"n".repeat(20)), "{markdown}");
    assert!(!markdown.contains(&todo), "{markdown}");
    assert!(
        !markdown.contains("## System"),
        "a file snapshot is never a message: {markdown}"
    );
    assert!(markdown.contains("- **Messages:** 2"), "{markdown}");
    assert!(
        markdown.contains(&format!("- **Period:** {SENT_AT} – {ANSWERED_AT}")),
        "{markdown}"
    );
}

#[test]
fn html_lists_attached_files_muted_and_counts_only_messages() {
    let (_dir, mut db) = database();
    let (id, _) = attached(&mut db);

    let html = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Html,
        None,
    ));

    assert!(
        html.contains("<div class=\"attached\">Attached: notes.txt (1.5 KB)</div>")
            && html.contains("<div class=\"attached\">Attached: todo.md (13 B)</div>"),
        "{html}"
    );
    assert!(!html.contains("<<<FILE"), "{html}");
    assert!(html.contains("<dt>Messages</dt><dd>2</dd>"), "{html}");
    assert!(
        html.contains(&format!("{SENT_AT} → {ANSWERED_AT} · 2 exchanges")),
        "{html}"
    );
}

#[test]
fn a_run_of_file_snapshots_with_no_user_message_after_it_is_a_file_row() {
    let (_dir, mut db) = database();
    let notes = build_snapshot_body("notes.txt", "abc");
    let id = store(
        &mut db,
        "Orphans",
        None,
        &[
            message(Role::User, "hello", SENT_AT),
            message(Role::Assistant, "hi", ANSWERED_AT),
            message(Role::System, &notes, "2026-03-01T10:05:00Z"),
        ],
    );

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    assert!(
        markdown.contains("## File · 2026-03-01T10:05:00Z\n\n*Attached: notes.txt (3 B)*\n\n---"),
        "{markdown}"
    );
    assert!(markdown.contains("- **Messages:** 2"), "{markdown}");
    assert!(
        markdown.contains(&format!("- **Period:** {SENT_AT} – {ANSWERED_AT}")),
        "the file row is outside the period: {markdown}"
    );
}

#[test]
fn jsonl_keeps_every_file_snapshot_line_exactly_as_stored() {
    let (_dir, mut db) = database();
    let notes = build_snapshot_body("notes.txt", "nnn");
    let todo = build_snapshot_body("todo.md", "ask {{char}} for {{user}}!");
    let session = Session {
        characters: vec![CharacterAttachment::new(
            db.insert_character(&card("Ada")).unwrap(),
        )],
        persona: Some(db.insert_persona(&persona("Ben")).unwrap()),
        ..Session::default()
    };
    let id = store_session(
        &mut db,
        session,
        &[
            message(Role::System, &notes, FIRST_FILE_AT),
            message(Role::System, &todo, SECOND_FILE_AT),
            message(Role::User, "see files, {{char}}", SENT_AT),
            message(Role::Assistant, "ok {{user}}", ANSWERED_AT),
        ],
    );
    regex_rules::create(&db, &export_rule("n", "X", &[Target::System])).unwrap();

    let file = export(&db, &Config::default(), &id, ExportFormat::Jsonl, None);

    let entries: Vec<serde_json::Value> = text(&file)
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let shown: Vec<(&str, bool, &str)> = entries
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["is_system"].as_bool().unwrap(),
                entry["mes"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("System", true, notes.as_str()),
            ("System", true, todo.as_str()),
            ("Ben", false, "see files, Ada"),
            ("Ada", false, "ok Ben"),
        ]
    );
    assert_eq!(entries[0]["send_date"], FIRST_FILE_AT);
}

/// A group of `cast` in order, holding a user message and then one reply per entry of `replies`
/// (its recorded speaker and text), each naming `{{char}}`. Returns its id.
fn store_group(
    db: &mut Database,
    cast: &[&CharacterId],
    replies: &[(Option<&CharacterId>, &str)],
) -> String {
    let mut session = Session {
        characters: cast
            .iter()
            .map(|id| CharacterAttachment::new((*id).clone()))
            .collect(),
        ..Session::default()
    };
    let mut parent = Some(
        session
            .tree
            .push(None, message(Role::User, "Hi all", SENT_AT)),
    );
    for (speaker, text) in replies {
        let mut reply = message(Role::Assistant, text, ANSWERED_AT);
        reply.speaker = speaker.cloned();
        parent = Some(session.tree.push(parent, reply));
    }
    insert_named(db, &session, "Group")
}

#[test]
fn a_group_labels_each_reply_with_its_speaker_and_fills_char_per_message() {
    let (_dir, mut db) = database();
    let bob = db.insert_character(&card("Bob")).unwrap();
    let ada = db.insert_character(&card("Ada")).unwrap();
    let id = store_group(
        &mut db,
        &[&bob, &ada],
        &[
            (Some(&ada), "I am {{char}}"),
            (None, "Unsigned, {{char}} here"),
            (Some(&bob), "Bob: stays in the body, I am {{char}}"),
        ],
    );
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    for expected in [
        format!("## Ada · {ANSWERED_AT}\n\nI am Ada\n"),
        format!("## Bob · {ANSWERED_AT}\n\nUnsigned, Bob here\n"),
        format!("## Bob · {ANSWERED_AT}\n\nBob: stays in the body, I am Bob\n"),
    ] {
        assert!(markdown.contains(&expected), "{markdown}");
    }
    assert_eq!(jsonl_names(&jsonl), ["User", "Ada", "Bob", "Bob"]);
}

#[test]
fn a_group_is_titled_and_described_by_its_whole_cast_in_cast_order() {
    let (_dir, mut db) = database();
    let bob = db.insert_character(&card("Bob")).unwrap();
    let ada = db.insert_character(&card("Ada")).unwrap();
    let eve = db.insert_character(&card("Eve")).unwrap();
    let id = store_group(&mut db, &[&bob, &ada, &eve], &[(Some(&ada), "Hi")]);
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    assert!(
        markdown.starts_with("# User & Bob, Ada, Eve\n"),
        "{markdown}"
    );
    assert_eq!(
        markdown_field(&markdown, "Characters").as_deref(),
        Some("Bob, Ada, Eve"),
        "a member who never spoke is still named"
    );
    assert_eq!(markdown_field(&markdown, "Character"), None);
    let header: serde_json::Value =
        serde_json::from_str(text(&jsonl).lines().next().unwrap()).unwrap();
    assert_eq!(header["character_name"], "Bob, Ada, Eve");
}

#[test]
fn a_deleted_member_keeps_its_replies_label_and_leaves_the_cast_and_position_0_to_the_next() {
    let (_dir, mut db) = database();
    let bob = db.insert_character(&card("Bob")).unwrap();
    let ada = db.insert_character(&card("Ada")).unwrap();
    let eve = db.insert_character(&card("Eve")).unwrap();
    let id = store_group(
        &mut db,
        &[&bob, &ada, &eve],
        &[(Some(&bob), "{{char}} speaks"), (None, "{{char}} speaks")],
    );
    db.delete_character(&bob).unwrap();
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let jsonl = export(&db, &config, &id, ExportFormat::Jsonl, None);

    assert!(markdown.starts_with("# User & Ada, Eve\n"), "{markdown}");
    assert_eq!(
        markdown_field(&markdown, "Characters").as_deref(),
        Some("Ada, Eve")
    );
    assert_eq!(jsonl_names(&jsonl), ["User", "Bob", "Ada"]);
    assert_eq!(
        jsonl_messages(&jsonl),
        ["Hi all", "{{char}} speaks", "Ada speaks"],
        "a deleted speaker leaves {{char}} raw; an unsigned reply is the new position 0's"
    );
}

#[test]
/// A cast stored with a deleted member, which only a group stored before a deletion left every
/// cast can hold.
fn a_legacy_group_left_with_one_live_member_names_it_as_its_character() {
    let (_dir, mut db) = database();
    let bob = db.insert_character(&card("Bob")).unwrap();
    let ada = db.insert_character(&card("Ada")).unwrap();
    db.delete_character(&bob).unwrap();
    let id = store_group(&mut db, &[&bob, &ada], &[(Some(&ada), "Hi")]);
    let config = Config::default();

    let markdown = text(&export(&db, &config, &id, ExportFormat::Markdown, None));
    let html = text(&export(&db, &config, &id, ExportFormat::Html, None));

    assert_eq!(
        markdown_field(&markdown, "Character").as_deref(),
        Some("Ada")
    );
    assert_eq!(markdown_field(&markdown, "Characters"), None, "{markdown}");
    assert!(html.contains("<dt>Character</dt><dd>Ada</dd>"), "{html}");
}

const SUMMARISED_AT: &str = "2026-03-01T10:02:00Z";
const REPLIED_AT: &str = "2026-03-01T10:03:00Z";

/// A condensed conversation: "old question" with a file attached and its answer, a Summary of
/// them, then "new question" and its answer.
fn condensed(db: &mut Database) -> String {
    condensed_nodes(db).0
}

/// [`condensed`], also returning the node of "old answer".
fn condensed_nodes(db: &mut Database) -> (String, NodeId) {
    let notes = build_snapshot_body("notes.txt", "abc");
    let (id, nodes) = store_nodes(
        db,
        "Condensed",
        None,
        &[
            message(Role::System, &notes, "2026-03-01T09:59:00Z"),
            message(Role::User, "old question", SENT_AT),
            message(Role::Assistant, "old answer", ANSWERED_AT),
            message(Role::Summary, "They talked.", SUMMARISED_AT),
            message(Role::User, "new question", SUMMARISED_AT),
            message(Role::Assistant, "new answer", REPLIED_AT),
        ],
    );
    (id, nodes[2])
}

#[test]
fn markdown_opens_the_condensed_run_with_a_divider_and_marks_each_heading() {
    let (_dir, mut db) = database();
    let id = condensed(&mut db);

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    let (head, body) = markdown.split_once("\n---\n\n").unwrap();
    assert!(head.contains("- **Messages:** 5"), "{markdown}");
    assert!(
        head.contains(&format!("- **Period:** {SENT_AT} – {REPLIED_AT}")),
        "{markdown}"
    );
    let headings: Vec<&str> = body.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(
        headings,
        [
            format!("## User · {SENT_AT} · condensed"),
            format!("## Assistant · {ANSWERED_AT} · condensed"),
            format!("## Summary · {SUMMARISED_AT}"),
            format!("## User · {SUMMARISED_AT}"),
            format!("## Assistant · {REPLIED_AT}"),
        ]
    );
    assert!(
        body.starts_with("*Not sent to the model*\n\n---\n\n## User"),
        "{markdown}"
    );
    assert_eq!(markdown.matches("Not sent to the model").count(), 1);
}

#[test]
fn a_range_ending_above_the_last_summary_marks_the_rows_the_chat_marks() {
    let (_dir, mut db) = database();
    let (id, old_answer) = condensed_nodes(&mut db);

    let markdown = text(
        &export_conversation(
            &db,
            &Config::default(),
            &id,
            RangeEnd::Message(old_answer),
            ExportFormat::Markdown,
            None,
        )
        .unwrap(),
    );

    let (_, body) = markdown.split_once("\n---\n\n").unwrap();
    let headings: Vec<&str> = body.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(
        headings,
        [
            format!("## User · {SENT_AT} · condensed"),
            format!("## Assistant · {ANSWERED_AT} · condensed"),
        ]
    );
    assert!(
        body.starts_with("*Not sent to the model*\n\n---\n\n## User"),
        "{markdown}"
    );
}

#[test]
fn a_range_ending_off_the_head_path_is_condensed_by_its_own_last_summary() {
    let (_dir, mut db) = database();
    let mut session = Session::default();
    let question = session
        .tree
        .push(None, message(Role::User, "old question", SENT_AT));
    let gist = session.tree.push(
        Some(question),
        message(Role::Summary, "Gist.", SUMMARISED_AT),
    );
    let later = session
        .tree
        .push(Some(gist), message(Role::User, "later", REPLIED_AT));
    session.tree.push(
        Some(question),
        message(Role::Assistant, "head answer", ANSWERED_AT),
    );
    let id = insert_named(&mut db, &session, "Off the head");

    let markdown = text(
        &export_conversation(
            &db,
            &Config::default(),
            &id,
            RangeEnd::Message(later),
            ExportFormat::Markdown,
            None,
        )
        .unwrap(),
    );

    let (_, body) = markdown.split_once("\n---\n\n").unwrap();
    let headings: Vec<&str> = body.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(
        headings,
        [
            format!("## User · {SENT_AT} · condensed"),
            format!("## Summary · {SUMMARISED_AT}"),
            format!("## User · {REPLIED_AT}"),
        ],
        "the head path has no Summary, so only the range's own can condense it"
    );
}

#[test]
fn a_file_row_above_the_last_summary_is_condensed_too() {
    let (_dir, mut db) = database();
    let notes = build_snapshot_body("notes.txt", "abc");
    let id = store(
        &mut db,
        "Orphan",
        None,
        &[
            message(Role::User, "hello", SENT_AT),
            message(Role::System, &notes, ANSWERED_AT),
            message(Role::Summary, "Gist.", SUMMARISED_AT),
        ],
    );

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    assert!(
        markdown.contains(&format!("## File · {ANSWERED_AT} · condensed\n")),
        "{markdown}"
    );
    assert!(
        markdown.contains(&format!("## Summary · {SUMMARISED_AT}\n")),
        "{markdown}"
    );
}

#[test]
fn a_conversation_with_no_summary_has_no_divider_and_no_condensed_mark() {
    let (_dir, mut db) = database();
    let id = greeting(&mut db);

    for format in ExportFormat::ALL {
        let rendered = text(&export(&db, &Config::default(), &id, format, None));
        assert!(!rendered.contains("Not sent to the model"), "{rendered}");
        for mark in ["· condensed", " condensed\"", "\"condensed\""] {
            assert!(!rendered.contains(mark), "{mark}: {rendered}");
        }
    }
}

#[test]
fn a_summary_at_the_start_condenses_nothing() {
    let (_dir, mut db) = database();
    let id = store(
        &mut db,
        "First",
        None,
        &[
            message(Role::Summary, "Gist.", SENT_AT),
            message(Role::User, "hi", ANSWERED_AT),
        ],
    );

    let markdown = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Markdown,
        None,
    ));

    assert!(!markdown.contains("Not sent to the model"), "{markdown}");
    assert!(markdown.contains("- **Messages:** 2"), "{markdown}");
}

#[test]
fn html_divides_and_mutes_the_condensed_turns_and_labels_the_summary() {
    let (_dir, mut db) = database();
    let id = condensed(&mut db);

    let html = text(&export(
        &db,
        &Config::default(),
        &id,
        ExportFormat::Html,
        None,
    ));

    assert!(html.contains("<dt>Messages</dt><dd>5</dd>"), "{html}");
    assert_eq!(html.matches("Not sent to the model</li>").count(), 1);
    assert_eq!(html.matches("class=\"turn user condensed\"").count(), 1);
    assert_eq!(
        html.matches("class=\"turn assistant condensed\"").count(),
        1
    );
    assert!(
        html.contains("<div class=\"speaker\">Summary</div>"),
        "{html}"
    );
    assert!(!html.contains("system condensed"), "{html}");
    let divider = html.find("Not sent to the model</li>").unwrap();
    let first_turn = html.find("class=\"turn user condensed\"").unwrap();
    let summary = html.find("<div class=\"speaker\">Summary</div>").unwrap();
    assert!(divider < first_turn && first_turn < summary, "{html}");
}

#[test]
fn jsonl_gives_every_line_its_role_and_marks_each_condensed_line() {
    let (_dir, mut db) = database();
    let id = condensed(&mut db);

    let file = export(&db, &Config::default(), &id, ExportFormat::Jsonl, None);

    let entries: Vec<serde_json::Value> = text(&file)
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let shown: Vec<(&str, &str, Option<bool>)> = entries
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["role"].as_str().unwrap(),
                entry.get("condensed").map(|c| c.as_bool().unwrap()),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("System", "system", Some(true)),
            ("User", "user", Some(true)),
            ("Assistant", "assistant", Some(true)),
            ("Summary", "summary", None),
            ("User", "user", None),
            ("Assistant", "assistant", None),
        ]
    );
    assert_eq!(entries[3]["is_system"], false);
}
