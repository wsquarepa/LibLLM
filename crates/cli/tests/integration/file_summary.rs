#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

//! Integration tests for how file summaries stand in for file snapshots in a summary prompt, and
//! for their rows going with their session, and for `admc` condensing a continued session before
//! its send.

use std::collections::HashMap;
use std::process::Stdio;

use adamantine_core::files::{
    FileSummary, FileSummaryStatus, NullFileSummaryLookup, build_snapshot_body, content_hash_hex,
    snapshot_inner_text,
};
use adamantine_core::session::{Message, Role, Session};
use adamantine_protocol::summarize::Summarizer;
use adamantine_storage::db::Database;
use adamantine_storage::db::file_summaries;
use rusqlite::Connection;
use tempfile::TempDir;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::common;

fn setup_conn(session_id: &str) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    adamantine_storage::db::migrations::run_migrations(&conn).unwrap();
    conn.execute(
        "INSERT INTO sessions (id, created_at, updated_at) VALUES (?1, 'now', 'now')",
        rusqlite::params![session_id],
    )
    .unwrap();
    conn
}

/// The summaries of `snapshot_body`'s file, as `status` with `summary`.
fn lookup_of(
    snapshot_body: &str,
    status: FileSummaryStatus,
    summary: &str,
) -> HashMap<String, FileSummary> {
    let hash = content_hash_hex(snapshot_inner_text(snapshot_body).as_bytes());
    HashMap::from([(
        hash,
        FileSummary {
            basename: "doc.md".to_owned(),
            summary: summary.to_owned(),
            status,
        },
    )])
}

#[test]
fn summary_substitution_in_summarize_prompt_hides_raw_body() {
    let snapshot_body = build_snapshot_body("doc.md", "SECRET_RAW_CONTENT");
    let lookup = lookup_of(&snapshot_body, FileSummaryStatus::Done, "FILE_SUMMARY");

    let msgs = [
        Message::new(Role::User, "hi".to_owned()),
        Message::new(Role::System, snapshot_body),
        Message::new(Role::Assistant, "reply".to_owned()),
    ];
    let refs: Vec<&Message> = msgs.iter().collect();
    let prompt = Summarizer::format_prompt(None, "Summarise.", &refs, &lookup);
    assert!(prompt.contains("FILE_SUMMARY"));
    assert!(!prompt.contains("SECRET_RAW_CONTENT"));
}

#[test]
fn failed_summary_produces_placeholder_in_prompt() {
    let snapshot_body = build_snapshot_body("doc.md", "SECRET_RAW_CONTENT");
    let lookup = lookup_of(
        &snapshot_body,
        FileSummaryStatus::Failed,
        "Too large to summarize",
    );

    let msgs = [Message::new(Role::System, snapshot_body)];
    let refs: Vec<&Message> = msgs.iter().collect();
    let prompt = Summarizer::format_prompt(None, "Summarise.", &refs, &lookup);
    assert!(prompt.contains("summary unavailable"));
    assert!(!prompt.contains("Too large to summarize"));
    assert!(!prompt.contains("SECRET_RAW_CONTENT"));
}

#[test]
fn cascade_delete_removes_summary_rows() {
    let conn = setup_conn("s1");
    file_summaries::insert_pending(&conn, "s1", "hash-a", "a.md").unwrap();
    assert!(
        file_summaries::lookup(&conn, "s1", "hash-a")
            .unwrap()
            .is_some()
    );

    conn.execute("DELETE FROM sessions WHERE id = 's1'", [])
        .unwrap();
    assert!(
        file_summaries::lookup(&conn, "s1", "hash-a")
            .unwrap()
            .is_none()
    );
}

#[test]
fn null_lookup_renders_placeholder() {
    let snapshot_body = build_snapshot_body("doc.md", "RAW_BODY_PRESENT");
    let msgs = [Message::new(Role::System, snapshot_body)];
    let refs: Vec<&Message> = msgs.iter().collect();
    let prompt = Summarizer::format_prompt(None, "Summarise.", &refs, &NullFileSummaryLookup);
    assert!(prompt.contains("summary unavailable"));
    assert!(!prompt.contains("RAW_BODY_PRESENT"));
}

const SESSION: &str = "existing";
const SUMMARY_TEXT: &str = "SUMMARY-MARKER";
const REPLY_TEXT: &str = "reply-marker";
/// A context of 2048 tokens triggers at 10%, which three of the six stored messages cross, and
/// keeps two units verbatim.
const CONDENSING_CONFIG: &str =
    "[summarization]\ncontext_size = 2048\ntrigger_percent = 10\nkeep_last = 2\n";

/// The history of `existing`: six messages of ninety tokens each, oldest first.
fn long_history() -> Vec<(Role, String)> {
    ["apple", "banana", "cherry", "date", "elder", "fig"]
        .into_iter()
        .enumerate()
        .map(|(index, word)| {
            let role = if index % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            (role, format!("{word} ").repeat(60))
        })
        .collect()
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// A data directory holding the session `existing`, and the directory the runs start from.
struct Fixture {
    files: TempDir,
    data: TempDir,
}

#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
impl Fixture {
    fn new(history: &[(Role, String)], config: &str) -> Self {
        let data = tempfile::tempdir().unwrap();
        let mut session = Session::default();
        for (role, text) in history {
            session
                .tree
                .push(session.tree.head(), Message::new(*role, text.clone()));
        }
        Database::open(&data.path().join("data.db"), None)
            .unwrap()
            .insert_session(SESSION, &session, None)
            .unwrap();
        std::fs::write(data.path().join("config.toml"), config).unwrap();
        Self {
            files: tempfile::tempdir().unwrap(),
            data,
        }
    }

    /// Continues `existing` with `message` against `server`, with `flags` added.
    async fn send(&self, server: &MockServer, message: &str, flags: &[&str]) -> Run {
        let mut command = std::process::Command::new(common::client_bin());
        command
            .current_dir(self.files.path())
            .arg("-d")
            .arg(self.data.path())
            .args(["--no-encrypt", "--api-url", &server.uri()])
            .args(["--continue", SESSION, "-m", message])
            .args(flags)
            .env_remove("ADAMANTINE_PASSKEY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        Run {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn stored_branch(&self) -> Vec<(Role, String)> {
        let db = Database::open_for_reading(&self.data.path().join("data.db"), None).unwrap();
        db.load_session(SESSION)
            .unwrap()
            .tree
            .branch_path()
            .into_iter()
            .map(|message| (message.role, message.content.clone()))
            .collect()
    }
}

/// How the server answers the summary request, which is the one that does not stream.
enum SummaryAnswer {
    Text(&'static str),
    Failure,
}

/// A server whose tokenizer counts a token per four bytes, whose streamed reply is
/// [`REPLY_TEXT`], and whose non-streamed request, which only condensing makes, gets `answer`.
#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
async fn server(answer: SummaryAnswer) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(|request: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            let bytes = body["content"].as_str().unwrap_or_default().len();
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "tokens": vec![0; bytes / 4] }))
        })
        .mount(&server)
        .await;
    let summary = match answer {
        SummaryAnswer::Text(text) => ResponseTemplate::new(200)
            .set_body_json(serde_json::json!({ "choices": [{ "text": text }] })),
        SummaryAnswer::Failure => ResponseTemplate::new(500).set_body_string("summary broke"),
    };
    Mock::given(method("POST"))
        .and(path("/completions"))
        .and(body_partial_json(serde_json::json!({ "stream": false })))
        .respond_with(summary)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .and(body_partial_json(serde_json::json!({ "stream": true })))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "data: {{\"choices\":[{{\"text\":\"{REPLY_TEXT}\"}}]}}\n\ndata: [DONE]\n\n"
        )))
        .mount(&server)
        .await;
    server
}

/// The prompts of the completion requests that stream (the send) or do not (the summary).
#[expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when its fixture cannot be built or observed"
)]
async fn prompts(server: &MockServer, streaming: bool) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/completions")
        .map(|request| serde_json::from_slice::<serde_json::Value>(&request.body).unwrap())
        .filter(|body| body["stream"] == streaming)
        .map(|body| body["prompt"].as_str().unwrap().to_owned())
        .collect()
}

fn summary_position(branch: &[(Role, String)]) -> Option<usize> {
    branch.iter().position(|(role, _)| *role == Role::Summary)
}

#[tokio::test]
async fn a_continued_session_over_the_trigger_is_condensed_before_the_send() {
    let fixture = Fixture::new(&long_history(), CONDENSING_CONFIG);
    let server = server(SummaryAnswer::Text(SUMMARY_TEXT)).await;

    let run = fixture.send(&server, "and then?", &[]).await;

    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{REPLY_TEXT}\n"));
    assert!(
        run.stderr.contains("Condensing conversation\u{2026}"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("Condensed 4 messages"),
        "{}",
        run.stderr
    );
    let branch = fixture.stored_branch();
    assert_eq!(summary_position(&branch), Some(4), "{branch:?}");
    assert_eq!(branch[4].1, SUMMARY_TEXT);
    assert!(branch[3].1.starts_with("date"), "{branch:?}");
    assert!(branch[5].1.starts_with("elder"), "{branch:?}");
    let summary_prompts = prompts(&server, false).await;
    assert_eq!(summary_prompts.len(), 1);
    assert!(summary_prompts[0].contains("apple") && summary_prompts[0].contains("date"));
    assert!(!summary_prompts[0].contains("elder"));
    let sent = prompts(&server, true).await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains(SUMMARY_TEXT), "{}", sent[0]);
    assert!(
        !sent[0].contains("apple") && sent[0].contains("elder"),
        "{}",
        sent[0]
    );
}

#[tokio::test]
async fn the_file_attached_to_the_message_counts_toward_the_trigger_and_is_kept_verbatim() {
    const MESSAGE: &str = "read @notes.md";
    let history = [
        (Role::User, "one".to_owned()),
        (Role::Assistant, "two".to_owned()),
        (Role::User, "three".to_owned()),
        (Role::Assistant, "four".to_owned()),
    ];
    let empty = Fixture::new(&history, CONDENSING_CONFIG);
    std::fs::write(empty.files.path().join("notes.md"), "").unwrap();
    let full = Fixture::new(&history, CONDENSING_CONFIG);
    std::fs::write(full.files.path().join("notes.md"), "lemon ".repeat(100)).unwrap();
    let (empty_server, full_server) = (
        server(SummaryAnswer::Text(SUMMARY_TEXT)).await,
        server(SummaryAnswer::Text(SUMMARY_TEXT)).await,
    );

    let (without, run) = tokio::join!(
        empty.send(&empty_server, MESSAGE, &[]),
        full.send(&full_server, MESSAGE, &[]),
    );

    assert_eq!(without.code, Some(0), "stderr: {}", without.stderr);
    assert!(!without.stderr.contains("Condensing"), "{}", without.stderr);
    assert_eq!(summary_position(&empty.stored_branch()), None);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(
        run.stderr.contains("Condensing conversation\u{2026}"),
        "{}",
        run.stderr
    );
    let sent = prompts(&full_server, true).await;
    assert!(
        sent.last().unwrap().contains("lemon"),
        "{}",
        sent.last().unwrap()
    );
    let summary_prompts = prompts(&full_server, false).await;
    assert_eq!(summary_prompts.len(), 1);
    assert!(
        !summary_prompts[0].contains("lemon"),
        "{}",
        summary_prompts[0]
    );
}

#[tokio::test]
async fn a_stored_file_snapshot_in_the_condensed_range_is_summarized_and_stands_in_by_its_summary()
{
    let file_text = "NOTES-RAW-TEXT";
    let mut history = vec![(Role::System, build_snapshot_body("notes.md", file_text))];
    history.extend(long_history());
    let fixture = Fixture::new(&history, CONDENSING_CONFIG);
    let server = server(SummaryAnswer::Text(SUMMARY_TEXT)).await;

    let run = fixture.send(&server, "and then?", &[]).await;

    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    let summary_prompts = prompts(&server, false).await;
    assert_eq!(
        summary_prompts.len(),
        2,
        "the file summary, then the summary: {summary_prompts:?}"
    );
    assert!(
        summary_prompts[0].contains(file_text),
        "{}",
        summary_prompts[0]
    );
    let conversation = &summary_prompts[1];
    assert!(
        conversation.contains(&format!(
            "The user attached a file \"notes.md\". Summary of its contents:\n{SUMMARY_TEXT}"
        )),
        "{conversation}"
    );
    assert!(!conversation.contains(file_text), "{conversation}");
    assert!(
        !prompts(&server, true).await[0].contains(file_text),
        "the condensed file is not sent"
    );
    let db = Database::open_for_reading(&fixture.data.path().join("data.db"), None).unwrap();
    let row = db
        .file_summary(SESSION, &content_hash_hex(file_text.as_bytes()))
        .unwrap()
        .expect("the file summary is stored");
    assert_eq!(
        (row.status, row.summary),
        (FileSummaryStatus::Done, SUMMARY_TEXT.to_owned())
    );
}

#[tokio::test]
async fn a_failing_summary_request_warns_and_the_send_still_succeeds() {
    let fixture = Fixture::new(&long_history(), CONDENSING_CONFIG);
    let server = server(SummaryAnswer::Failure).await;

    let run = fixture.send(&server, "and then?", &[]).await;

    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{REPLY_TEXT}\n"));
    assert!(
        run.stderr.contains("Condensing conversation\u{2026}"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr
            .contains("Warning: could not condense the conversation"),
        "{}",
        run.stderr
    );
    let branch = fixture.stored_branch();
    assert_eq!(summary_position(&branch), None, "{branch:?}");
    assert_eq!(branch.len(), 8);
    assert_eq!(branch[7].1, REPLY_TEXT);
    assert_eq!(prompts(&server, true).await.len(), 1);
}

#[tokio::test]
async fn no_summarize_sends_without_condensing() {
    let fixture = Fixture::new(&long_history(), CONDENSING_CONFIG);
    let server = server(SummaryAnswer::Text(SUMMARY_TEXT)).await;

    let run = fixture
        .send(&server, "and then?", &["--no-summarize"])
        .await;

    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{REPLY_TEXT}\n"));
    assert!(!run.stderr.contains("ondens"), "{}", run.stderr);
    assert_eq!(summary_position(&fixture.stored_branch()), None);
    assert!(prompts(&server, false).await.is_empty());
    assert!(prompts(&server, true).await[0].contains("apple"));
}

#[tokio::test]
async fn disabled_in_config_sends_without_condensing() {
    let fixture = Fixture::new(
        &long_history(),
        &format!("{CONDENSING_CONFIG}enabled = false\n"),
    );
    let server = server(SummaryAnswer::Text(SUMMARY_TEXT)).await;

    let run = fixture.send(&server, "and then?", &[]).await;

    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(!run.stderr.contains("ondens"), "{}", run.stderr);
    assert!(prompts(&server, false).await.is_empty());
}
