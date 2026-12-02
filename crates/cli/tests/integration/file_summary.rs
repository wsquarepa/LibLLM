#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

//! Integration tests for how file summaries stand in for file snapshots in a summary prompt, and
//! for their rows going with their session.

use std::collections::HashMap;

use adamantine_core::files::{
    FileSummary, FileSummaryStatus, NullFileSummaryLookup, build_snapshot_body, content_hash_hex,
    snapshot_inner_text,
};
use adamantine_core::session::{Message, Role};
use adamantine_protocol::summarize::Summarizer;
use adamantine_storage::db::file_summaries;
use rusqlite::Connection;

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
