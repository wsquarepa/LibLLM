//! v19 links every session to a system prompt and drops the prompt text sessions stored
//! (ADR-0028). It runs on slug data: a session's character column holds a card's slug or, for
//! sessions `admc -c` created, the card's name.

use std::collections::HashSet;

use adamantine_core::session::now_iso8601;
use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, CharacterPresence, built_in_for};
use adamantine_core::text::folded_name;
use rusqlite::{Connection, params};
use uuid::Uuid;

use super::migrated_id;
use crate::db::read_uuid;
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 19;

/// What classifying a session reads from the session row.
struct StoredSession {
    id: String,
    /// The name the session is listed under.
    title: String,
    character: Option<String>,
    cast_size: u32,
    text: Option<String>,
}

impl StoredSession {
    fn character_presence(&self) -> CharacterPresence {
        if self.character.is_some() || self.cast_size > 0 {
            CharacterPresence::WithCharacter
        } else {
            CharacterPresence::WithoutCharacter
        }
    }

    /// Whether its character column names a stored card, as a slug or else as a card's name. A
    /// group has no single card.
    fn has_card(&self, cards: &HashSet<String>) -> bool {
        self.cast_size < 2
            && self
                .character
                .as_ref()
                .is_some_and(|character| cards.contains(character))
    }
}

/// A prompt made from session text that matches no stored prompt.
#[derive(Debug, PartialEq, Eq)]
struct GeneratedPrompt {
    id: Uuid,
    name: String,
    content: String,
}

/// The link of every session, and the prompts to store before the links are written.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    links: Vec<(String, Uuid)>,
    generated: Vec<GeneratedPrompt>,
}

/// Classifies each session's stored text in order: blank text links the type's built-in; text
/// equal to a stored prompt's body, both trimmed, links that prompt; text in a session whose card
/// exists is that card rendered and links Roleplay; any other text becomes a prompt that every
/// session holding the same trimmed text links. A generated prompt is named after the first such
/// session in `sessions` order, `<title> prompt`, with " 2", " 3" and so on when the name is
/// taken ignoring case among `taken_names` and the prompts generated before it.
///
/// `prompts` are the stored prompts' ids and bodies in order of preference, `cards` the stored
/// cards' slugs and names.
fn plan(
    sessions: &[StoredSession],
    prompts: &[(Uuid, String)],
    cards: &HashSet<String>,
    taken_names: &[String],
) -> Plan {
    let mut taken: HashSet<String> = taken_names.iter().map(|name| folded_name(name)).collect();
    let mut generated: Vec<GeneratedPrompt> = Vec::new();
    let links = sessions
        .iter()
        .map(|session| {
            let text = session.text.as_deref().unwrap_or("").trim();
            let id = if text.is_empty() {
                built_in_for(session.character_presence())
            } else if let Some((id, _)) = prompts.iter().find(|(_, body)| body.trim() == text) {
                *id
            } else if session.has_card(cards) {
                built_in_for(CharacterPresence::WithCharacter)
            } else if let Some(prompt) = generated.iter().find(|prompt| prompt.content == text) {
                prompt.id
            } else {
                let name = free_name(&generated_name(&session.title), &mut taken);
                let id = migrated_id("session-system-prompt", &session.id);
                generated.push(GeneratedPrompt {
                    id,
                    name,
                    content: text.to_owned(),
                });
                id
            };
            (session.id.clone(), id)
        })
        .collect();
    Plan { links, generated }
}

fn generated_name(title: &str) -> String {
    match title.trim() {
        "" => "Session prompt".to_owned(),
        title => format!("{title} prompt"),
    }
}

/// `base`, or `base` with the first numeric suffix from 2 that is not in `taken`, which the
/// returned name is added to.
fn free_name(base: &str, taken: &mut HashSet<String>) -> String {
    let name = std::iter::once(base.to_owned())
        .chain((2..).map(|suffix| format!("{base} {suffix}")))
        .find(|name| !taken.contains(&folded_name(name)))
        .unwrap_or_else(|| unreachable!("the suffixes never run out"));
    taken.insert(folded_name(&name));
    name
}

fn query_error(context: &str) -> impl FnOnce(rusqlite::Error) -> DbError {
    move |source| DbError::Query {
        context: context.to_owned(),
        source,
    }
}

fn stored_sessions(conn: &Connection) -> Result<Vec<StoredSession>> {
    let mut statement = conn
        .prepare(
            "SELECT s.id, COALESCE(s.custom_name, s.display_name, ''), s.character,
                    (SELECT COUNT(*) FROM session_characters c WHERE c.session_id = s.id),
                    s.system_prompt
             FROM sessions s ORDER BY s.created_at, s.rowid",
        )
        .map_err(query_error(
            "failed to prepare reading the sessions' system prompts",
        ))?;
    statement
        .query_map([], |row| {
            Ok(StoredSession {
                id: row.get(0)?,
                title: row.get(1)?,
                character: row.get(2)?,
                cast_size: row.get(3)?,
                text: row.get(4)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(query_error("failed to read the sessions' system prompts"))
}

fn stored_prompts(conn: &Connection) -> Result<Vec<(Uuid, String, String)>> {
    let mut statement = conn
        .prepare("SELECT id, name, content FROM system_prompts ORDER BY builtin DESC, name_folded")
        .map_err(query_error("failed to prepare reading the system prompts"))?;
    statement
        .query_map([], |row| Ok((read_uuid(row, 0)?, row.get(1)?, row.get(2)?)))
        .and_then(Iterator::collect)
        .map_err(query_error("failed to read the system prompts"))
}

fn card_keys(conn: &Connection) -> Result<HashSet<String>> {
    let mut statement = conn
        .prepare("SELECT slug, name FROM characters")
        .map_err(query_error("failed to prepare reading the character cards"))?;
    let pairs: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .and_then(Iterator::collect)
        .map_err(query_error("failed to read the character cards"))?;
    Ok(pairs
        .into_iter()
        .flat_map(|(slug, name)| [slug, name])
        .collect())
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    let sessions = stored_sessions(conn)?;
    let stored = stored_prompts(conn)?;
    let prompts: Vec<(Uuid, String)> = stored
        .iter()
        .map(|(id, _, content)| (*id, content.clone()))
        .collect();
    let names: Vec<String> = stored.into_iter().map(|(_, name, _)| name).collect();
    let plan = plan(&sessions, &prompts, &card_keys(conn)?, &names);

    let now = now_iso8601();
    for prompt in &plan.generated {
        conn.execute(
            "INSERT INTO system_prompts (id, name, name_folded, content, builtin, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
            params![
                prompt.id.to_string(),
                prompt.name,
                folded_name(&prompt.name),
                prompt.content,
                now
            ],
        )
        .map_err(|source| DbError::Query {
            context: format!(
                "failed to store the system prompt {} named {:?} made from session text",
                prompt.id, prompt.name
            ),
            source,
        })?;
    }
    conn.execute_batch(&format!(
        "ALTER TABLE sessions ADD COLUMN system_prompt_id TEXT NOT NULL
             DEFAULT '{ASSISTANT_SYSTEM_PROMPT_ID}' REFERENCES system_prompts(id);
         CREATE INDEX idx_sessions_system_prompt ON sessions(system_prompt_id);"
    ))
    .map_err(query_error(
        "failed to add the sessions' system prompt link",
    ))?;
    for (session, prompt) in &plan.links {
        conn.execute(
            "UPDATE sessions SET system_prompt_id = ?1 WHERE id = ?2",
            params![prompt.to_string(), session],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to link session {session} to system prompt {prompt}"),
            source,
        })?;
    }
    conn.execute_batch("ALTER TABLE sessions DROP COLUMN system_prompt;")
        .map_err(query_error(
            "failed to drop the sessions' stored system prompt text",
        ))
}

#[cfg(test)]
mod tests {
    use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};
    use rusqlite::{Connection, params};
    use uuid::{Uuid, uuid};

    use crate::db::migrations::run_migrations;
    use crate::db::migrations::tests::run_migrations_through;
    use crate::db::migrations::v6::table_columns;
    use crate::db::prompts;

    const MUSE_ID: Uuid = uuid!("00000000-0000-4000-8000-00000000000a");
    const TAKEN_ID: Uuid = uuid!("00000000-0000-4000-8000-00000000000b");

    fn insert_v18_prompt(conn: &Connection, id: Uuid, name: &str, content: &str) {
        conn.execute(
            "INSERT INTO system_prompts (id, name, name_folded, content, builtin, created_at, updated_at)
             VALUES (?1, ?2, lower(?2), ?3, 0, 'then', 'then')",
            params![id.to_string(), name, content],
        )
        .unwrap();
    }

    fn insert_v18_card(conn: &Connection, slug: &str, name: &str) {
        conn.execute(
            "INSERT INTO characters (slug, name, description, personality, scenario, first_mes,
                 mes_example, system_prompt, post_history_instructions, created_at, updated_at)
             VALUES (?1, ?2, '', '', '', '', '', '', '', 'then', 'then')",
            params![slug, name],
        )
        .unwrap();
    }

    /// A session created at `created_at`, listed as `title`, with `character` in its character
    /// column and `text` as its stored prompt.
    fn insert_v18_session(
        conn: &Connection,
        id: &str,
        title: &str,
        created_at: &str,
        character: Option<&str>,
        text: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO sessions (id, display_name, character, system_prompt, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![id, title, character, text, created_at],
        )
        .unwrap();
    }

    fn links(conn: &Connection) -> Vec<(String, String)> {
        let mut statement = conn
            .prepare(
                "SELECT s.id, p.name FROM sessions s
                 JOIN system_prompts p ON p.id = s.system_prompt_id ORDER BY s.id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn stored_prompt_text_becomes_a_link_classified_in_order() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, 18);
        insert_v18_prompt(&conn, MUSE_ID, "Muse", "Be poetic.");
        insert_v18_prompt(&conn, TAKEN_ID, "work PROMPT", "Already here.");
        insert_v18_card(&conn, "ada", "Ada Lovelace");
        insert_v18_card(&conn, "bob", "Bob");

        // Step 1: no text, or only whitespace, links the type's built-in.
        insert_v18_session(&conn, "1-plain-null", "Chat", "t1", None, None);
        insert_v18_session(&conn, "1-card-blank", "Ada", "t1", Some("ada"), Some(" \n"));
        // Step 2: text equal to a stored prompt's body, both trimmed, links that prompt.
        insert_v18_session(
            &conn,
            "2-muse",
            "Poem",
            "t1",
            Some("ada"),
            Some(" Be poetic.\n"),
        );
        // Step 3: text in a session whose card exists, by slug or by name, is the card rendered.
        insert_v18_session(
            &conn,
            "3-by-slug",
            "Ada",
            "t1",
            Some("ada"),
            Some("You are Ada."),
        );
        insert_v18_session(
            &conn,
            "3-by-name",
            "Ada",
            "t1",
            Some("Ada Lovelace"),
            Some("Ada."),
        );
        // Step 4: any other text becomes a prompt shared by every session holding it.
        insert_v18_session(
            &conn,
            "4-no-card",
            "Haunt",
            "t1",
            Some("ghost"),
            Some("Boo."),
        );
        insert_v18_session(
            &conn,
            "4-work-later",
            "Later",
            "t3",
            None,
            Some("Be terse."),
        );
        insert_v18_session(
            &conn,
            "4-work-first",
            "Work",
            "t2",
            None,
            Some("Be terse.\n"),
        );
        insert_v18_session(
            &conn,
            "4-group",
            "Ada, Bob",
            "t1",
            None,
            Some("Take turns."),
        );
        insert_v18_session(&conn, "1-group-blank", "Ada, Bob", "t1", None, None);
        for session in ["4-group", "1-group-blank"] {
            for (index, slug) in ["ada", "bob"].iter().enumerate() {
                conn.execute(
                    "INSERT INTO session_characters (session_id, slug, attach_index, talkativeness, action_points)
                     VALUES (?1, ?2, ?3, 0.5, 0.0)",
                    params![session, slug, index as i64],
                )
                .unwrap();
            }
        }

        run_migrations(&conn).unwrap();

        let link = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        assert_eq!(
            links(&conn),
            [
                link("1-card-blank", "Roleplay"),
                link("1-group-blank", "Roleplay"),
                link("1-plain-null", "Assistant"),
                link("2-muse", "Muse"),
                link("3-by-name", "Roleplay"),
                link("3-by-slug", "Roleplay"),
                link("4-group", "Ada, Bob prompt"),
                link("4-no-card", "Haunt prompt"),
                link("4-work-first", "Work prompt 2"),
                link("4-work-later", "Work prompt 2"),
            ]
        );
        let bodies: Vec<(String, String)> = prompts::list(&conn)
            .unwrap()
            .into_iter()
            .filter(|prompt| ![MUSE_ID, TAKEN_ID].contains(&prompt.id) && !prompt.builtin)
            .map(|prompt| (prompt.name, prompt.content))
            .collect();
        assert_eq!(
            bodies,
            [
                link("Ada, Bob prompt", "Take turns."),
                link("Haunt prompt", "Boo."),
                link("Work prompt 2", "Be terse."),
            ]
        );
        let built_ins: Vec<Uuid> = prompts::list(&conn)
            .unwrap()
            .into_iter()
            .filter(|prompt| prompt.builtin)
            .map(|prompt| prompt.id)
            .collect();
        assert_eq!(
            built_ins,
            [ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID]
        );
        let columns = table_columns(&conn, "sessions").unwrap();
        assert!(
            !columns.iter().any(|column| column == "system_prompt"),
            "{columns:?}"
        );
    }

    #[test]
    fn the_link_is_a_foreign_key_to_a_stored_prompt() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s', 'now', 'now')",
            [],
        )
        .unwrap();

        let unknown = conn.execute(
            "UPDATE sessions SET system_prompt_id = ?1 WHERE id = 's'",
            [Uuid::nil().to_string()],
        );
        let cleared = conn.execute(
            "UPDATE sessions SET system_prompt_id = NULL WHERE id = 's'",
            [],
        );

        assert!(unknown.is_err(), "a link to no prompt is refused");
        assert!(cleared.is_err(), "a session cannot lose its link");
    }
}
