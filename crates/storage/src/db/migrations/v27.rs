//! v27 strips the speaker's name from group replies 3.x saved (ADR-0019).
//!
//! 3.x opened a group reply with its speaker's card name and ": " and stored that prefix in the
//! reply's text; a reply now stores its body only and the prompt adds the prefix from the
//! recorded speaker. An assistant message whose text starts with its recorded speaker's stored
//! name and ": ", matched exactly, loses that prefix once. A deleted character keeps its name, so
//! its replies are stripped too. A message with no recorded speaker is left as it is. This runs
//! after v22, which records each speaker as a card UUID.

use rusqlite::Connection;

use super::query_error;
use crate::error::Result;

pub(super) const VERSION: i64 = 27;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    // SQLite's length() and substr() both count characters in text, so the prefix compared is
    // exactly the name and ": ", and the body kept starts right after it.
    let stripped = conn
        .execute(
            "UPDATE messages SET content = substr(content, length(speaker.name) + 3)
             FROM characters AS speaker
             WHERE speaker.id = messages.speaker_id
               AND messages.role = 'assistant'
               AND substr(messages.content, 1, length(speaker.name) + 2) = speaker.name || ': '",
            [],
        )
        .map_err(query_error(
            "failed to strip the speaker's name from the group replies 3.x saved",
        ))?;
    if stripped > 0 {
        tracing::info!(stripped, "group_reply_migration.prefixes_stripped");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::VERSION;
    use crate::db::migrations::run_migrations;
    use crate::db::migrations::tests::run_migrations_through;

    /// A database at the schema before this migration holding `sql`'s rows.
    fn previous_schema_with(sql: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, VERSION - 1);
        conn.execute_batch(sql).unwrap();
        conn
    }

    #[test]
    fn a_reply_loses_its_speakers_name_prefix_and_every_other_message_is_unchanged() {
        let conn = previous_schema_with(
            "INSERT INTO characters (id, name, name_key, created_at, updated_at, deleted_at)
             VALUES
                 ('ada', 'Ada', 'ada', 'then', 'then', NULL),
                 ('bob', 'Bob', 'bob', 'then', 'then', NULL),
                 ('gone', 'Gone Away', 'gone away', 'then', 'then', 'then');
             INSERT INTO sessions (id, created_at, updated_at) VALUES ('group', 'then', 'then');
             INSERT INTO messages (id, session_id, role, content, timestamp, speaker_id) VALUES
                 (0, 'group', 'user', 'Ada: are you there?', 'then', NULL),
                 (1, 'group', 'assistant', 'Ada: Hello.', 'then', 'ada'),
                 (2, 'group', 'assistant', 'Gone Away: Farewell.', 'then', 'gone'),
                 (3, 'group', 'assistant', 'Ada: Unrecorded.', 'then', NULL),
                 (4, 'group', 'assistant', 'Ada: Not me.', 'then', 'bob'),
                 (5, 'group', 'assistant', 'bob: Lowercase.', 'then', 'bob'),
                 (6, 'group', 'assistant', 'Bob:No space.', 'then', 'bob'),
                 (7, 'group', 'assistant', 'Bob: Bob: Once.', 'then', 'bob');",
        );

        run_migrations(&conn).unwrap();

        let contents: Vec<String> = conn
            .prepare("SELECT content FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            contents,
            [
                "Ada: are you there?",
                "Hello.",
                "Farewell.",
                "Ada: Unrecorded.",
                "Ada: Not me.",
                "bob: Lowercase.",
                "Bob:No space.",
                "Bob: Once.",
            ]
        );
    }
}
