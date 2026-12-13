//! Session persistence: insert, load, list, delete, and incremental message updates.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use super::{Database, sampling_presets};
use crate::error::{DbError, Result, query_error};
use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    ActionValueChange, CharacterAttachment, ChatMode, DEFAULT_TALKATIVENESS,
};
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{Message, MessageTree, Node, NodeId, Role, Session, now_iso8601};
use adamantine_core::system_prompt::{CharacterPresence, built_in_for};
use adamantine_core::text::error_chain;

type SessionRow = (
    Option<String>, // model
    Option<CharacterId>,
    Option<PersonaId>,
    Option<i64>,    // head_id
    Option<String>, // chat_mode
    Option<String>, // scenario
    Option<String>, // author_note
    i64,            // author_note_depth
    i64,            // author_note_at_top
);

/// What [`load_session_cast`] reads from a session's row: its character, persona, speaker mode
/// and scenario.
type CastRow = (
    Option<CharacterId>,
    Option<PersonaId>,
    Option<String>,
    Option<String>,
);

pub struct SessionListEntry {
    pub id: String,
    /// The name the user chose, else the one derived from the session's characters.
    pub name: String,
    /// The solo character; `None` for a session with no character or a group.
    pub character: Option<CharacterId>,
    /// The session's persona, if it has one.
    pub persona: Option<PersonaId>,
    /// A group's cast, in order; empty for any other session.
    pub cast: Vec<CharacterId>,
    pub message_count: usize,
    pub updated_at: String,
    /// The message at the session's head, which ends the branch a chat shows. `None` for a
    /// session with no message there.
    pub last_message: Option<LastMessage>,
}

/// A session's last message as a listing carries it, with its content as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastMessage {
    pub role: Role,
    pub content: String,
    pub timestamp: String,
    /// The group member who wrote a group reply, `None` for any other message.
    pub speaker: Option<CharacterId>,
}

const BLANK_SESSION_NAME: &str = "Assistant";

/// The name `session` is listed under until the user names it: its one character's name, its
/// cast's names joined, or the blank session's name. A deleted character keeps its name, so
/// every stored character has one. Errors with [`DbError::CharacterNotFound`] for a character
/// that is not stored.
fn derived_name(conn: &Connection, session: &Session) -> Result<String> {
    if session.characters.len() <= 1 {
        return compute_legacy_mirror(session).map_or_else(
            || Ok(BLANK_SESSION_NAME.to_owned()),
            |id| super::characters::load_character_name(conn, &id),
        );
    }
    let names = session
        .characters
        .iter()
        .map(|c| super::characters::load_character_name(conn, &c.id))
        .collect::<Result<Vec<_>>>()?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    Ok(join_truncated_names(&names))
}

/// Gives every session whose character or cast holds the card `id` the name [`derived_name`]
/// would derive now, so that a renamed card's sessions are listed under its new name before they
/// are next saved. A name the user chose stays in front of it, and the activity time is kept.
pub(super) fn rename_sessions_of_character(conn: &Connection, id: &CharacterId) -> Result<()> {
    let failed = |context: &str| {
        query_error(format!(
            "failed to {context} of the sessions of character {id}"
        ))
    };
    let sessions: Vec<String> = conn
        .prepare(
            "SELECT id FROM sessions
             WHERE character_id = ?1
                OR id IN (SELECT session_id FROM session_characters WHERE character_id = ?1)",
        )
        .and_then(|mut statement| {
            statement
                .query_map([id.to_string()], |row| row.get(0))?
                .collect()
        })
        .map_err(failed("list the names"))?;
    for session_id in sessions {
        store_derived_name(conn, &session_id)?;
    }
    Ok(())
}

/// Lists the session `session_id` under the name [`derived_name`] derives from its character
/// or cast now. A name the user chose stays in front of it, and the activity time is kept.
fn store_derived_name(conn: &Connection, session_id: &str) -> Result<()> {
    let name = derived_name(conn, &load_session_cast(conn, session_id)?)?;
    conn.execute(
        "UPDATE sessions SET display_name = ?1 WHERE id = ?2",
        params![name, session_id],
    )
    .map_err(query_error(format_args!(
        "failed to store the derived name of session {session_id}"
    )))?;
    Ok(())
}

/// Takes the character `id`, which is being deleted, out of every group cast that holds it, so
/// a group goes on with its live members and its messages keep naming the deleted one as their
/// speaker. A group left with one member becomes that member's one-character session, whose
/// member row is reset to what a new one-character session stores (first, with the default
/// talkativeness and no action points), so no group tuning outlives the group. A
/// one-character session keeps its link to `id`. Each group that changed is listed under its
/// remaining cast. Returns how many sessions link `id` as their character or cast member.
///
/// It writes more than once, so a caller runs it inside the transaction that deletes `id`.
pub(super) fn release_deleted_character(conn: &Connection, id: &CharacterId) -> Result<usize> {
    let linked = super::session_usage::with_character(conn, id)?;
    let failed = |context: &str| {
        query_error(format!(
            "failed to {context} character {id} leaving the group casts"
        ))
    };
    let groups: Vec<String> = conn
        .prepare(
            "SELECT session_id FROM session_characters
             WHERE character_id = ?1
               AND session_id IN (
                   SELECT session_id FROM session_characters
                   GROUP BY session_id HAVING COUNT(*) > 1
               )",
        )
        .and_then(|mut statement| {
            statement
                .query_map([id.to_string()], |row| row.get(0))?
                .collect()
        })
        .map_err(failed("list the groups of"))?;
    for session_id in groups {
        conn.execute(
            "DELETE FROM session_characters WHERE session_id = ?1 AND character_id = ?2",
            params![session_id, id.to_string()],
        )
        .map_err(failed("take out"))?;
        conn.execute(
            "UPDATE sessions SET character_id = (
                 SELECT character_id FROM session_characters WHERE session_id = ?1
             )
             WHERE id = ?1
               AND (SELECT COUNT(*) FROM session_characters WHERE session_id = ?1) = 1",
            params![session_id],
        )
        .map_err(failed("make a one-character session of a group without"))?;
        conn.execute(
            "UPDATE session_characters SET attach_index = 0, talkativeness = ?2, action_points = 0
             WHERE session_id = ?1
               AND (SELECT COUNT(*) FROM session_characters WHERE session_id = ?1) = 1",
            params![session_id, f64::from(DEFAULT_TALKATIVENESS)],
        )
        .map_err(failed("reset the remaining member of a group without"))?;
        store_derived_name(conn, &session_id)?;
    }
    Ok(linked)
}

fn join_truncated_names(names: &[&str]) -> String {
    if names.len() <= 3 {
        names.join(", ")
    } else {
        format!(
            "{}, {}, {}, +{} more",
            names[0],
            names[1],
            names[2],
            names.len() - 3,
        )
    }
}

/// The character to write into `sessions.character_id` for back-compat: solo sessions
/// (`characters.len() <= 1`) mirror their attachment; group sessions return None.
///
/// The `or_else(session.character.clone())` branch is a back-compat bridge for
/// sessions whose `characters` Vec was never populated (e.g. legacy in-memory state
/// before group-chat code wires `characters`). `load_session` synthesizes a single
/// attachment from `sessions.character_id` on the next read, so the round-trip is preserved.
fn compute_legacy_mirror(session: &Session) -> Option<CharacterId> {
    if session.characters.len() <= 1 {
        session
            .characters
            .first()
            .map(|a| a.id.clone())
            .or_else(|| session.character.clone())
    } else {
        None
    }
}

fn author_note_columns(session: &Session) -> (Option<&str>, i64, i64) {
    match session.author_note.as_ref() {
        Some(note) => (
            Some(note.text.as_str()),
            note.depth as i64,
            note.at_top as i64,
        ),
        None => (None, i64::from(DEFAULT_DEPTH), 0),
    }
}

fn insert_session_row(conn: &Connection, id: &str, session: &Session, name: &str) -> Result<()> {
    let now = now_iso8601();
    let legacy_mirror = compute_legacy_mirror(session);
    let head_id = session.tree.head().map(|h| h as i64);
    let (note_text, note_depth, note_at_top) = author_note_columns(session);

    conn.execute(
        "INSERT INTO sessions (id, display_name, model, system_prompt_id, character_id, persona_id, head_id, chat_mode, scenario, created_at, updated_at, author_note, author_note_depth, author_note_at_top)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            id,
            name,
            session.model,
            default_system_prompt(session).to_string(),
            legacy_mirror.as_ref().map(CharacterId::to_string),
            session.persona.as_ref().map(PersonaId::to_string),
            head_id,
            session.chat_mode.as_db_str(),
            session.scenario,
            now,
            now,
            note_text,
            note_depth,
            note_at_top,
        ],
    )
    .map_err(query_error("failed to insert session row"))?;
    Ok(())
}

/// An SQL condition on a `sessions` row: whether it has a character, one or a cast. A group has
/// attachment rows and no legacy character mirror.
pub(super) const HAS_CHARACTER: &str = "(character_id IS NOT NULL OR EXISTS (
    SELECT 1 FROM session_characters WHERE session_id = sessions.id
))";

/// The system prompt a new row for `session` links: its type's built-in (ADR-0028). A stored
/// session's link changes only through its own operations, never through a save.
fn default_system_prompt(session: &Session) -> Uuid {
    built_in_for(session.character_presence())
}

/// Upsert the `sessions` row without deleting it.
/// Preserves the existing row id so `ON DELETE CASCADE` dependants
/// (messages, session_worldbooks, file_summaries) are not wiped.
fn upsert_session_row(conn: &Connection, id: &str, session: &Session) -> Result<()> {
    let now = now_iso8601();
    let legacy_mirror = compute_legacy_mirror(session);
    let name = derived_name(conn, session)?;
    let head_id = session.tree.head().map(|h| h as i64);
    let (note_text, note_depth, note_at_top) = author_note_columns(session);

    conn.execute(
        "INSERT INTO sessions (id, display_name, model, system_prompt_id, character_id, persona_id, head_id, chat_mode, scenario, created_at, updated_at, author_note, author_note_depth, author_note_at_top)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13)
         ON CONFLICT(id) DO UPDATE SET
            display_name = excluded.display_name,
            model = excluded.model,
            character_id = excluded.character_id,
            persona_id = excluded.persona_id,
            head_id = excluded.head_id,
            chat_mode = excluded.chat_mode,
            scenario = excluded.scenario,
            updated_at = excluded.updated_at,
            author_note = excluded.author_note,
            author_note_depth = excluded.author_note_depth,
            author_note_at_top = excluded.author_note_at_top",
        params![
            id,
            name,
            session.model,
            default_system_prompt(session).to_string(),
            legacy_mirror.as_ref().map(CharacterId::to_string),
            session.persona.as_ref().map(PersonaId::to_string),
            head_id,
            session.chat_mode.as_db_str(),
            session.scenario,
            now,
            note_text,
            note_depth,
            note_at_top,
        ],
    )
    .map_err(query_error("failed to upsert session row"))?;
    Ok(())
}

fn write_messages_and_worldbooks(conn: &Connection, id: &str, session: &Session) -> Result<()> {
    for node in session.tree.nodes() {
        let preferred_child_id = session
            .tree
            .preferred_child_map()
            .get(&node.id)
            .map(|&c| c as i64);
        conn.execute(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp, thought_seconds, speaker_id, pre_turn_action_points)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                node.id as i64,
                id,
                node.parent.map(|p| p as i64),
                preferred_child_id,
                node.message.role.to_string(),
                node.message.content,
                node.message.timestamp,
                node.message.thought_seconds.map(i64::from),
                node.message.speaker.as_ref().map(CharacterId::to_string),
                node.message.pre_turn_action_points,
            ],
        )
        .map_err(query_error("failed to insert message row"))?;
    }

    // A book deleted while this copy of the session was open has had its attachment removed
    // with it, so an id with no book is not written back.
    for worldbook_id in &session.worldbooks {
        let inserted = conn
            .execute(
                "INSERT INTO session_worldbooks (session_id, worldbook_id)
                 SELECT ?1, id FROM worldbooks WHERE id = ?2",
                params![id, worldbook_id.to_string()],
            )
            .map_err(query_error("failed to insert session_worldbooks row"))?;
        if inserted == 0 {
            tracing::debug!(session = %id, worldbook = %worldbook_id, "db.session.worldbook_link_dropped");
        }
    }

    Ok(())
}

fn write_session_characters(
    conn: &Connection,
    id: &str,
    characters: &[CharacterAttachment],
) -> Result<()> {
    // Wipe-and-rewrite: callers do not pre-delete (unlike messages/session_worldbooks
    // which are cleared in save_session before the corresponding writer is called).
    conn.execute(
        "DELETE FROM session_characters WHERE session_id = ?1",
        params![id],
    )
    .map_err(query_error("failed to clear session_characters"))?;

    for (idx, attachment) in characters.iter().enumerate() {
        conn.execute(
            "INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness, action_points)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                attachment.id.to_string(),
                idx as i64,
                attachment.talkativeness as f64,
                attachment.action_points as f64,
            ],
        )
        .map_err(query_error("failed to insert session_characters row"))?;
    }
    Ok(())
}

/// Opens a transaction that holds the write lock from its first statement.
///
/// A deferred transaction whose first statement reads (connecting the `messages_fts` virtual
/// table on a fresh connection does) and then writes fails at once with "database is locked"
/// while another connection writes: SQLite does not run the busy handler to upgrade a read
/// transaction to a write. Taking the lock up front makes the write wait for the busy timeout.
/// Errors with [`DbError::Query`] when the lock is still held elsewhere once that timeout ends.
fn begin_write(conn: &mut Connection) -> Result<Transaction<'_>> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(query_error("failed to begin write transaction"))
}

fn insert(
    conn: &mut Connection,
    id: &str,
    session: &Session,
    name: &str,
    sampling_preset: Option<Uuid>,
) -> Result<()> {
    let node_count = session.tree.node_count();
    let worldbook_count = session.worldbooks.len();
    adamantine_core::timed_result!(
        tracing::Level::INFO,
        "db.session.insert",
        session_id = id,
        node_count = node_count,
        worldbook_count = worldbook_count
        ; {
            let tx = begin_write(conn)?;
            insert_session_row(&tx, id, session, name)?;
            write_messages_and_worldbooks(&tx, id, session)?;
            write_session_characters(&tx, id, &session.characters)?;
            if let Some(preset) = sampling_preset {
                sampling_presets::link_session(&tx, id, preset)?;
            }
            tx.commit().map_err(query_error("failed to commit session insert"))?;
            Ok(())
        }
    )
}

/// The ids of the branch path that ends in `leaf`, first message first, or nothing when the
/// session has no such message.
fn path_to(conn: &Connection, session_id: &str, leaf: NodeId) -> Result<Vec<i64>> {
    let failed = |source| {
        query_error(format_args!(
            "failed to read the path to message {leaf} of session {session_id}"
        ))(source)
    };
    let mut statement = conn
        .prepare(
            "WITH RECURSIVE path(id, parent_id, steps) AS (
                 SELECT id, parent_id, 0 FROM messages WHERE session_id = ?1 AND id = ?2
                 UNION ALL
                 SELECT m.id, m.parent_id, path.steps + 1
                 FROM messages m JOIN path ON m.id = path.parent_id
                 WHERE m.session_id = ?1
             )
             SELECT id FROM path ORDER BY steps DESC",
        )
        .map_err(&failed)?;
    let rows = statement
        .query_map(params![session_id, leaf as i64], |row| row.get(0))
        .map_err(&failed)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(&failed)
}

/// Copies the messages of `path` into the session `fork_id` as one branch, numbered from zero
/// because the message tree is loaded by position.
fn copy_path(conn: &Connection, source_id: &str, fork_id: &str, path: &[i64]) -> Result<()> {
    let failed = |source| {
        query_error(format_args!(
            "failed to copy messages of session {source_id}"
        ))(source)
    };
    let mut statement = conn
        .prepare(
            "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp, thought_seconds, speaker_id, pre_turn_action_points)
             SELECT ?1, ?2, ?3, ?4, role, content, timestamp, thought_seconds, speaker_id, pre_turn_action_points
             FROM messages WHERE session_id = ?5 AND id = ?6",
        )
        .map_err(&failed)?;
    for (position, &source_node) in path.iter().enumerate() {
        let id = position as i64;
        let parent = (position > 0).then(|| id - 1);
        let child = (position + 1 < path.len()).then(|| id + 1);
        statement
            .execute(params![id, fork_id, parent, child, source_id, source_node])
            .map_err(&failed)?;
    }
    Ok(())
}

/// The name the session shows: the one the user chose, else the one derived from its
/// characters. Errors with [`DbError::SessionNotFound`] when no such session exists.
fn session_name(conn: &Connection, id: &str) -> Result<String> {
    conn.query_row(
        "SELECT COALESCE(custom_name, display_name, '') FROM sessions WHERE id = ?1",
        params![id],
        |row| row.get(0),
    )
    .optional()
    .map_err(query_error(format_args!(
        "failed to read the name of session {id}"
    )))?
    .ok_or_else(|| DbError::SessionNotFound { id: id.to_owned() })
}

/// Loads all message rows for `session_id` and assembles the arena tree.
/// `head_id` comes from the sessions row.
fn load_message_tree(
    conn: &Connection,
    session_id: &str,
    head_id: Option<i64>,
) -> Result<MessageTree> {
    let mut stmt = conn
        .prepare(
            "SELECT id, parent_id, preferred_child_id, role, content, timestamp, thought_seconds, speaker_id, pre_turn_action_points
             FROM messages WHERE session_id = ?1 ORDER BY id",
        )
        .map_err(query_error("failed to prepare message query"))?;

    let mut nodes: Vec<Node> = Vec::new();
    let mut preferred_child: HashMap<NodeId, NodeId> = HashMap::new();

    let rows = stmt
        .query_map(params![session_id], |row| {
            let msg_id: i64 = row.get(0)?;
            let parent_id: Option<i64> = row.get(1)?;
            let preferred_child_id: Option<i64> = row.get(2)?;
            let role_str: String = row.get(3)?;
            let content: String = row.get(4)?;
            let timestamp: String = row.get(5)?;
            let thought_seconds: Option<i64> = row.get(6)?;
            let speaker = super::read_optional_uuid(row, 7)?.map(CharacterId::from_uuid);
            let pre_turn_action_points: Option<String> = row.get(8)?;
            Ok((
                msg_id,
                parent_id,
                preferred_child_id,
                role_str,
                content,
                timestamp,
                thought_seconds,
                speaker,
                pre_turn_action_points,
            ))
        })
        .map_err(query_error("failed to query messages"))?;

    for row in rows {
        let (
            msg_id,
            parent_id,
            preferred_child_id,
            role_str,
            content,
            timestamp,
            thought_seconds,
            speaker,
            pre_turn_action_points,
        ) = row.map_err(query_error("failed to read message row"))?;

        let role: Role = role_str.parse().map_err(|_| {
            query_error(format_args!("invalid role in message {msg_id}: {role_str}"))(
                rusqlite::Error::InvalidColumnType(
                    3,
                    role_str.clone(),
                    rusqlite::types::Type::Text,
                ),
            )
        })?;
        let thought_seconds: Option<u32> =
            thought_seconds.and_then(|seconds| u32::try_from(seconds).ok());

        let node = Node {
            id: msg_id as usize,
            parent: parent_id.map(|p| p as usize),
            children: Vec::new(),
            message: Message {
                role,
                content,
                timestamp,
                thought_seconds,
                speaker,
                pre_turn_action_points,
            },
        };

        if let Some(child_id) = preferred_child_id {
            preferred_child.insert(msg_id as usize, child_id as usize);
        }

        nodes.push(node);
    }

    for i in 0..nodes.len() {
        if let Some(parent_id) = nodes[i].parent {
            let child_id = nodes[i].id;
            if let Some(parent_node) = nodes.get_mut(parent_id) {
                parent_node.children.push(child_id);
            }
        }
    }

    let head = head_id.map(|h| h as usize);
    Ok(MessageTree::from_parts(nodes, head, preferred_child))
}

/// The World books attached to the session, in attaching order.
fn load_session_worldbooks(conn: &Connection, session_id: &str) -> Result<Vec<Uuid>> {
    let mut wb_stmt = conn
        .prepare("SELECT worldbook_id FROM session_worldbooks WHERE session_id = ?1 ORDER BY rowid")
        .map_err(query_error("failed to prepare worldbooks query"))?;
    let wb_rows = wb_stmt
        .query_map(params![session_id], |row| super::read_uuid(row, 0))
        .map_err(query_error("failed to query worldbooks"))?;
    wb_rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(query_error("failed to read worldbook row"))
}

/// Group-chat character attachments ordered by `attach_index`. When the
/// session predates group chat (no attachment rows), falls back to a single
/// attachment built from the legacy `character_id` column.
fn load_session_characters(
    conn: &Connection,
    session_id: &str,
    legacy_character: Option<&CharacterId>,
) -> Result<Vec<adamantine_core::group_chat::CharacterAttachment>> {
    let mut ch_stmt = conn
        .prepare(
            "SELECT character_id, talkativeness, action_points
             FROM session_characters WHERE session_id = ?1
             ORDER BY attach_index",
        )
        .map_err(query_error("failed to prepare session_characters query"))?;
    let ch_rows = ch_stmt
        .query_map(params![session_id], |row| {
            let id = CharacterId::from_uuid(super::read_uuid(row, 0)?);
            let talkativeness: f64 = row.get(1)?;
            let action_points: f64 = row.get(2)?;
            Ok(adamantine_core::group_chat::CharacterAttachment {
                id,
                talkativeness: talkativeness as f32,
                action_points: action_points as f32,
            })
        })
        .map_err(query_error("failed to query session_characters"))?;
    let mut characters: Vec<adamantine_core::group_chat::CharacterAttachment> = ch_rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(query_error("failed to read session_characters row"))?;

    if characters.is_empty()
        && let Some(id) = legacy_character
    {
        characters.push(adamantine_core::group_chat::CharacterAttachment {
            id: id.clone(),
            talkativeness: 1.0,
            action_points: 0.0,
        });
    }

    Ok(characters)
}

/// The session `id` with only its character, persona, cast, speaker mode and scenario read, every
/// other field left at its default: what deciding its type and card, editing its group, or naming
/// its messages' authors needs, without its message tree. Errors with
/// [`DbError::SessionNotFound`] when no such session exists.
fn load_session_cast(conn: &Connection, id: &str) -> Result<Session> {
    let (character, persona, chat_mode, scenario): CastRow = conn
        .query_row(
            "SELECT character_id, persona_id, chat_mode, scenario FROM sessions WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    super::read_optional_uuid(row, 0)?.map(CharacterId::from_uuid),
                    super::read_optional_uuid(row, 1)?.map(PersonaId::from_uuid),
                    row.get(2)?,
                    row.get(3)?,
                ))
            },
        )
        .optional()
        .map_err(query_error(format_args!(
            "failed to load the cast of session {id}"
        )))?
        .ok_or_else(|| DbError::SessionNotFound { id: id.to_owned() })?;
    let characters = load_session_characters(conn, id, character.as_ref())?;
    Ok(Session {
        character,
        persona,
        characters,
        chat_mode: stored_chat_mode(chat_mode.as_deref()),
        scenario,
        ..Session::default()
    })
}

/// The speaker mode a session's `chat_mode` column names, the default for none or an unknown one.
fn stored_chat_mode(column: Option<&str>) -> ChatMode {
    ChatMode::from_db_str(column.unwrap_or("")).unwrap_or_default()
}

/// The cast of every group, in order, by session id.
fn load_group_casts(conn: &Connection) -> Result<HashMap<String, Vec<CharacterId>>> {
    let failed = query_error("failed to list the casts of the group sessions");
    let mut statement = conn
        .prepare(
            "SELECT session_id, character_id FROM session_characters
             WHERE session_id IN (
                 SELECT session_id FROM session_characters
                 GROUP BY session_id HAVING COUNT(*) > 1
             )
             ORDER BY session_id, attach_index",
        )
        .map_err(&failed)?;
    let rows = statement
        .query_map([], |row| {
            let session: String = row.get(0)?;
            Ok((session, CharacterId::from_uuid(super::read_uuid(row, 1)?)))
        })
        .map_err(&failed)?;
    let mut casts: HashMap<String, Vec<CharacterId>> = HashMap::new();
    for row in rows {
        let (session, member) = row.map_err(&failed)?;
        casts.entry(session).or_default().push(member);
    }
    Ok(casts)
}

/// The last message of the session `session_id` from its columns, which are all null when the
/// session has none. A role that cannot be read is logged and the message left out, so that one
/// damaged message does not take the whole listing with it.
fn read_last_message(
    session_id: &str,
    role: Option<String>,
    content: Option<String>,
    timestamp: Option<String>,
    speaker: Option<CharacterId>,
) -> Option<LastMessage> {
    let (role, content, timestamp) = (role?, content?, timestamp?);
    match role.parse() {
        Ok(role) => Some(LastMessage {
            role,
            content,
            timestamp,
            speaker,
        }),
        Err(error) => {
            tracing::warn!(session_id, role, error = %error_chain(&error), "db.session.list.invalid_role");
            None
        }
    }
}

/// The author's note depth stored as `raw` for the session `session_id`. A value no depth can
/// have is logged and read as [`DEFAULT_DEPTH`].
fn note_depth(session_id: &str, raw: i64) -> u32 {
    u32::try_from(raw).unwrap_or_else(|_| {
        tracing::warn!(
            session_id,
            raw,
            default = DEFAULT_DEPTH,
            "db.session.author_note_depth_out_of_range"
        );
        DEFAULT_DEPTH
    })
}

/// The columns of a stored session that follow from its solo character.
pub struct CharacterBinding {
    pub id: CharacterId,
    /// Shown in session listings until the user names the session.
    pub name: String,
}

/// What a turn changes on its session besides adding messages. `None` keeps what is stored.
#[derive(Debug, Default)]
pub struct SessionChanges {
    pub persona: Option<PersonaId>,
    pub scenario: Option<String>,
}

fn replace_message(conn: &Connection, session_id: &str, node: &Node) -> Result<()> {
    let updated = conn
        .execute(
            "UPDATE messages SET parent_id = ?3, role = ?4, content = ?5, timestamp = ?6,
             thought_seconds = ?7, speaker_id = ?8, pre_turn_action_points = ?9
             WHERE session_id = ?1 AND id = ?2",
            params![
                session_id,
                node.id as i64,
                node.parent.map(|parent| parent as i64),
                node.message.role.to_string(),
                node.message.content,
                node.message.timestamp,
                node.message.thought_seconds.map(i64::from),
                node.message.speaker.as_ref().map(CharacterId::to_string),
                node.message.pre_turn_action_points,
            ],
        )
        .map_err(query_error(format_args!(
            "failed to replace message {} of session {session_id}",
            node.id
        )))?;
    if updated == 0 {
        insert_message(conn, session_id, node)?;
    }
    Ok(())
}

fn insert_message(conn: &Connection, session_id: &str, node: &Node) -> Result<()> {
    conn.execute(
        "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp, thought_seconds, speaker_id, pre_turn_action_points)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            node.id as i64,
            session_id,
            node.parent.map(|p| p as i64),
            Option::<i64>::None,
            node.message.role.to_string(),
            node.message.content,
            node.message.timestamp,
            node.message.thought_seconds.map(i64::from),
            node.message.speaker.as_ref().map(CharacterId::to_string),
            node.message.pre_turn_action_points,
        ],
    )
    .map_err(query_error(format_args!("failed to insert message {}", node.id)))?;
    Ok(())
}

/// The writes of [`Database::append_nodes`], inside the caller's transaction.
fn write_appended(tx: &Transaction<'_>, session_id: &str, nodes: &[Node]) -> Result<()> {
    for node in nodes {
        let taken: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id = ?1 AND id = ?2)",
                params![session_id, node.id as i64],
                |row| row.get(0),
            )
            .map_err(query_error(format_args!(
                "failed to check whether message {} exists",
                node.id
            )))?;
        if taken {
            return Err(DbError::MessageIdTaken {
                session_id: session_id.to_owned(),
                node_id: node.id,
            });
        }
        insert_message(tx, session_id, node)?;
        if let Some(parent) = node.parent {
            update_preferred_child(tx, session_id, parent, node.id)?;
        }
    }
    if let Some(last) = nodes.last() {
        update_head(tx, session_id, Some(last.id))?;
    }
    Ok(())
}

fn update_head(conn: &Connection, session_id: &str, head_id: Option<NodeId>) -> Result<()> {
    let now = now_iso8601();
    let head_id_display = head_id
        .map(|h| h.to_string())
        .unwrap_or_else(|| "none".to_owned());
    let result = conn
        .execute(
            "UPDATE sessions SET head_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![head_id.map(|h| h as i64), now, session_id],
        )
        .map_err(query_error("failed to update session head"));
    match &result {
        Ok(affected) => tracing::debug!(
            session_id = session_id,
            head_id = head_id_display,
            result = "ok",
            affected = affected,
            "db.session.head"
        ),
        Err(err) => tracing::error!(
            session_id = session_id,
            result = "error",
            error = %error_chain(&err),
            "db.session.head"
        ),
    }
    result.map(|_| ())
}

fn update_preferred_child(
    conn: &Connection,
    session_id: &str,
    parent_id: NodeId,
    child_id: NodeId,
) -> Result<()> {
    let result = conn
        .execute(
            "UPDATE messages SET preferred_child_id = ?1 WHERE session_id = ?2 AND id = ?3",
            params![child_id as i64, session_id, parent_id as i64],
        )
        .map_err(query_error("failed to update preferred_child"));
    match &result {
        Ok(affected) => tracing::debug!(
            session_id = session_id,
            parent_id = parent_id,
            child_id = child_id,
            result = "ok",
            affected = affected,
            "db.session.preferred_child"
        ),
        Err(err) => tracing::error!(
            session_id = session_id,
            parent_id = parent_id,
            child_id = child_id,
            result = "error",
            error = %error_chain(&err),
            "db.session.preferred_child"
        ),
    }
    result.map(|_| ())
}

impl Database {
    /// The session `id` with only its character, persona, cast, speaker mode and scenario read,
    /// every other field left at its default: what deciding its type and card, editing its group,
    /// or naming its messages' authors needs, without its message tree. Errors with
    /// [`DbError::SessionNotFound`] when no such session exists.
    pub fn load_session_cast(&self, id: &str) -> Result<Session> {
        load_session_cast(&self.conn, id)
    }

    /// The name the session shows. Errors with [`DbError::SessionNotFound`] for an unknown
    /// session.
    pub fn session_name(&self, id: &str) -> Result<String> {
        session_name(&self.conn, id)
    }

    pub fn update_head(&self, session_id: &str, head_id: Option<NodeId>) -> Result<()> {
        update_head(&self.conn, session_id, head_id)
    }

    pub fn update_preferred_child(
        &self,
        session_id: &str,
        parent_id: NodeId,
        child_id: NodeId,
    ) -> Result<()> {
        update_preferred_child(&self.conn, session_id, parent_id, child_id)
    }

    pub fn insert_session(&mut self, id: &str, session: &Session) -> Result<()> {
        let name = derived_name(&self.conn, session)?;
        self.insert_session_as(id, session, &name)
    }

    /// Stores `session` under `name` instead of the name derived from its characters' names.
    pub fn insert_session_as(&mut self, id: &str, session: &Session, name: &str) -> Result<()> {
        insert(&mut self.conn, id, session, name, None)
    }

    /// Stores `session` under the name derived from its characters' names, linked to the sampling
    /// preset `sampling_preset`. A missing preset is `SamplingPresetNotFound`, and nothing is
    /// stored.
    pub fn insert_session_sampled(
        &mut self,
        id: &str,
        session: &Session,
        sampling_preset: Uuid,
    ) -> Result<()> {
        let name = derived_name(&self.conn, session)?;
        insert(&mut self.conn, id, session, &name, Some(sampling_preset))
    }

    /// Like [`Self::insert_session_as`], linked to the sampling preset `sampling_preset` in the
    /// same transaction. A missing preset is `SamplingPresetNotFound`, and nothing is stored.
    pub fn insert_session_linked(
        &mut self,
        id: &str,
        session: &Session,
        name: &str,
        sampling_preset: Uuid,
    ) -> Result<()> {
        insert(&mut self.conn, id, session, name, Some(sampling_preset))
    }

    /// Binds the session to one character, or to none with `None`, in one transaction. The
    /// messages are not touched, so it is safe while a reply is being stored. A system prompt link
    /// equal to the old type's built-in moves to the new type's built-in in the same write, and any
    /// other link stays. Errors with [`DbError::SessionNotFound`] when no such session exists.
    pub fn set_session_character(
        &mut self,
        id: &str,
        binding: Option<&CharacterBinding>,
    ) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.set_character", session_id = id ; {
            let tx = begin_write(&mut self.conn)?;
            let (character, name) = match binding {
                Some(binding) => (Some(binding.id.to_string()), binding.name.as_str()),
                None => (None, BLANK_SESSION_NAME),
            };
            let affected = tx
                .execute(
                    &format!(
                        "UPDATE sessions
                         SET character_id = ?1, display_name = ?2,
                             system_prompt_id = CASE
                                 WHEN system_prompt_id = CASE WHEN {HAS_CHARACTER} THEN ?4 ELSE ?5 END
                                 THEN ?6 ELSE system_prompt_id END
                         WHERE id = ?3"
                    ),
                    params![
                        character,
                        name,
                        id,
                        built_in_for(CharacterPresence::WithCharacter).to_string(),
                        built_in_for(CharacterPresence::WithoutCharacter).to_string(),
                        built_in_for(character.as_ref().map_or(
                            CharacterPresence::WithoutCharacter,
                            |_| CharacterPresence::WithCharacter,
                        ))
                        .to_string(),
                    ],
                )
                .map_err(query_error("failed to set the session character"))?;
            if affected == 0 {
                return Err(DbError::SessionNotFound { id: id.to_owned() });
            }
            tx.execute(
                "DELETE FROM session_characters WHERE session_id = ?1",
                params![id],
            )
            .map_err(query_error("failed to clear session_characters"))?;
            if let Some(character) = character {
                tx.execute(
                    "INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness, action_points)
                     VALUES (?1, ?2, 0, 1.0, 0.0)",
                    params![id, character],
                )
                .map_err(query_error("failed to insert session_characters row"))?;
            }
            tx.commit().map_err(query_error("failed to commit session character"))
        })
    }

    /// Stores `chat_mode` and `scenario` for the session `id` and rewrites its cast as `cast`
    /// makes it from the cast as stored, in one transaction, so that `cast` sees action values a
    /// running turn chain stored a moment before. The session is listed under the name derived
    /// from its new cast. The messages, the solo character and the persona are not touched.
    /// Errors with [`DbError::SessionNotFound`] when no such session exists, and nothing is
    /// stored.
    pub fn replace_session_cast(
        &mut self,
        id: &str,
        chat_mode: ChatMode,
        scenario: Option<&str>,
        cast: impl FnOnce(&[CharacterAttachment]) -> Vec<CharacterAttachment>,
    ) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.replace_cast", session_id = id ; {
            let tx = begin_write(&mut self.conn)?;
            let affected = tx
                .execute(
                    "UPDATE sessions SET chat_mode = ?1, scenario = ?2 WHERE id = ?3",
                    params![chat_mode.as_db_str(), scenario, id],
                )
                .map_err(query_error(format_args!(
                    "failed to store the speaker mode and scenario of session {id}"
                )))?;
            if affected == 0 {
                return Err(DbError::SessionNotFound { id: id.to_owned() });
            }
            let stored = load_session_characters(&tx, id, None)?;
            write_session_characters(&tx, id, &cast(&stored))?;
            store_derived_name(&tx, id)?;
            tx.commit().map_err(query_error("failed to commit replace_session_cast"))
        })
    }

    /// The World books the session attaches itself, in attaching order. Errors with
    /// [`DbError::SessionNotFound`] when no such session exists.
    pub fn session_worldbooks(&self, id: &str) -> Result<Vec<Uuid>> {
        if !self.session_exists(id)? {
            return Err(DbError::SessionNotFound { id: id.to_owned() });
        }
        load_session_worldbooks(&self.conn, id)
    }

    /// Attaches the World book `worldbook` to the session, or detaches it. Attaching a book already
    /// attached keeps its place in the order, and detaching one that is not attached changes nothing.
    /// The messages are not touched, so it is safe while a reply is being stored. Errors with
    /// [`DbError::SessionNotFound`] and [`DbError::WorldbookNotFound`].
    pub fn set_session_worldbook(&self, id: &str, worldbook: Uuid, attached: bool) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.set_worldbook", session_id = id ; {
            if !self.session_exists(id)? {
                return Err(DbError::SessionNotFound { id: id.to_owned() });
            }
            let sql = if attached {
                "INSERT OR IGNORE INTO session_worldbooks (session_id, worldbook_id)
                 SELECT ?1, id FROM worldbooks WHERE id = ?2"
            } else {
                "DELETE FROM session_worldbooks WHERE session_id = ?1 AND worldbook_id = ?2"
            };
            self.conn.execute(sql, params![id, worldbook.to_string()])
                .map_err(query_error("failed to set a session World book"))?;
            if attached && !load_session_worldbooks(&self.conn, id)?.contains(&worldbook) {
                return Err(DbError::WorldbookNotFound { id: worldbook });
            }
            Ok(())
        })
    }

    pub fn save_session(&mut self, id: &str, session: &Session) -> Result<()> {
        let node_count = session.tree.node_count();
        let worldbook_count = session.worldbooks.len();
        adamantine_core::timed_result!(
            tracing::Level::INFO,
            "db.session.save",
            session_id = id,
            node_count = node_count,
            worldbook_count = worldbook_count
            ; {
                let tx = begin_write(&mut self.conn)?;
                upsert_session_row(&tx, id, session)?;
                tx.execute("DELETE FROM messages WHERE session_id = ?1", params![id])
                    .map_err(query_error("failed to clear messages"))?;
                tx.execute(
                    "DELETE FROM session_worldbooks WHERE session_id = ?1",
                    params![id],
                )
                .map_err(query_error("failed to clear session_worldbooks"))?;
                write_messages_and_worldbooks(&tx, id, session)?;
                write_session_characters(&tx, id, &session.characters)?;
                tx.commit().map_err(query_error("failed to commit session save"))?;
                Ok(())
            }
        )
    }

    /// Stores the session `fork_id` as a copy of `source_id` that holds only the branch path
    /// ending in `leaf`, which becomes its head. It keeps every setting and link of the source
    /// and is listed under the custom name `fork_name` makes of the source's listed name. The
    /// source is not changed, and the fork is stored whole or not at all. The fork gets the
    /// source's `done` and `failed` file summaries for the file snapshots it holds.
    ///
    /// Errors with [`DbError::SessionNotFound`] or [`DbError::MessageNotFound`].
    pub fn fork_session(
        &mut self,
        source_id: &str,
        fork_id: &str,
        leaf: NodeId,
        fork_name: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        adamantine_core::timed_result!(
            tracing::Level::INFO,
            "db.session.fork",
            session_id = source_id,
            fork_id = fork_id,
            node_id = leaf
            ; {
                let tx = begin_write(&mut self.conn)?;
                let name = session_name(&tx, source_id)?;
                let path = path_to(&tx, source_id, leaf)?;
                let Some(head) = path.len().checked_sub(1) else {
                    return Err(DbError::MessageNotFound {
                        session_id: source_id.to_owned(),
                        node_id: leaf,
                    });
                };
                let now = now_iso8601();
                // A column added to `sessions` belongs here unless it describes the one session.
                tx.execute(
                    "INSERT INTO sessions (id, custom_name, head_id, created_at, updated_at, display_name, model, system_prompt_id, character_id, persona_id, sampling_preset_id, chat_mode, scenario, author_note, author_note_depth, author_note_at_top)
                     SELECT ?1, ?2, ?3, ?4, ?4, display_name, model, system_prompt_id, character_id, persona_id, sampling_preset_id, chat_mode, scenario, author_note, author_note_depth, author_note_at_top
                     FROM sessions WHERE id = ?5",
                    params![fork_id, fork_name(&name), head as i64, now, source_id],
                )
                .map_err(query_error(format_args!(
                    "failed to copy the row of session {source_id}"
                )))?;
                copy_path(&tx, source_id, fork_id, &path)?;
                super::file_summaries::copy_for_fork(&tx, source_id, fork_id)?;
                for links in [
                    "INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness, action_points)
                     SELECT ?1, character_id, attach_index, talkativeness, action_points
                     FROM session_characters WHERE session_id = ?2",
                    "INSERT INTO session_worldbooks (session_id, worldbook_id)
                     SELECT ?1, worldbook_id FROM session_worldbooks WHERE session_id = ?2
                     ORDER BY rowid",
                ] {
                    tx.execute(links, params![fork_id, source_id])
                        .map_err(query_error(format_args!(
                            "failed to copy the links of session {source_id}"
                        )))?;
                }
                tx.commit().map_err(query_error("failed to commit session fork"))?;
                Ok(())
            }
        )
    }

    /// The session `id` with its whole message tree. Errors with [`DbError::SessionNotFound`] when
    /// no such session exists.
    pub fn load_session(&self, id: &str) -> Result<Session> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.load", session_id = id ; {
                let (
                    model,
                    character,
                    persona,
                    head_id,
                    chat_mode_str,
                    scenario,
                    author_note_text,
                    author_note_depth,
                    author_note_at_top,
                ): SessionRow = self.conn
                    .query_row(
                        "SELECT model, character_id, persona_id, head_id,
                                chat_mode, scenario,
                                author_note, author_note_depth, author_note_at_top
                         FROM sessions WHERE id = ?1",
                        params![id],
                        |row| {
                            Ok((
                                row.get(0)?,
                                super::read_optional_uuid(row, 1)?.map(CharacterId::from_uuid),
                                super::read_optional_uuid(row, 2)?.map(PersonaId::from_uuid),
                                row.get(3)?,
                                row.get(4)?,
                                row.get(5)?,
                                row.get(6)?,
                                row.get(7)?,
                                row.get(8)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(query_error(format_args!("failed to load session {id}")))?
                    .ok_or_else(|| DbError::SessionNotFound { id: id.to_owned() })?;

                let chat_mode = stored_chat_mode(chat_mode_str.as_deref());

                let tree = load_message_tree(&self.conn, id, head_id)?;
                let worldbooks = load_session_worldbooks(&self.conn, id)?;
                let characters = load_session_characters(&self.conn, id, character.as_ref())?;

                let author_note = AuthorNote::from_row_parts(
                    author_note_text,
                    note_depth(id, author_note_depth),
                    author_note_at_top != 0,
                );

                Ok(Session {
                    tree,
                    model,
                    character,
                    worldbooks,
                    persona,
                    scenario,
                    characters,
                    chat_mode,
                    author_note,
                })
        })
    }

    /// The session's author's note as stored: its text, which is empty when there is no note, and
    /// the depth and pin that apply once there is one. Errors with [`DbError::SessionNotFound`]
    /// for an unknown session.
    pub fn session_author_note(&self, id: &str) -> Result<AuthorNote> {
        let (text, depth, at_top): (Option<String>, i64, i64) = self.conn
            .query_row(
                "SELECT author_note, author_note_depth, author_note_at_top FROM sessions WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(query_error(format_args!("failed to load the author's note of session {id}")))?
            .ok_or_else(|| DbError::SessionNotFound { id: id.to_owned() })?;
        Ok(AuthorNote {
            text: text.unwrap_or_default(),
            depth: note_depth(id, depth),
            at_top: at_top != 0,
        })
    }

    /// Stores the session's author's note; text that is blank stores no note and keeps the depth
    /// and pin. Errors with [`DbError::SessionNotFound`] for an unknown session.
    pub fn set_session_author_note(&self, id: &str, note: &AuthorNote) -> Result<()> {
        let text = (!note.is_blank()).then_some(note.text.as_str());
        let affected = self.conn
            .execute(
                "UPDATE sessions SET author_note = ?1, author_note_depth = ?2, author_note_at_top = ?3
                 WHERE id = ?4",
                params![text, note.depth, note.at_top, id],
            )
            .map_err(query_error(format_args!(
                "failed to store the author's note of session {id}"
            )))?;
        if affected == 0 {
            return Err(DbError::SessionNotFound { id: id.to_owned() });
        }
        Ok(())
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionListEntry>> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.list", ; {
            // Each session's last message comes with its whole content, so a listing reads as much
            // as those messages hold. Cut the content here if listing ever measures slow.
            let mut stmt = self.conn
                .prepare(
                    "SELECT s.id, COALESCE(s.custom_name, s.display_name), s.updated_at,
                            COUNT(m.id) AS message_count, s.character_id, s.persona_id,
                            last.role, last.content, last.timestamp, last.speaker_id
                     FROM sessions s
                     LEFT JOIN messages m ON m.session_id = s.id
                     LEFT JOIN messages last ON last.session_id = s.id AND last.id = s.head_id
                     GROUP BY s.id
                     ORDER BY s.updated_at DESC, s.rowid DESC",
                )
                .map_err(query_error("failed to prepare list_sessions query"))?;

            let rows = stmt
                .query_map([], |row| {
                    let id: String = row.get(0)?;
                    let name: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                    let updated_at: String = row.get(2)?;
                    let message_count: i64 = row.get(3)?;
                    let character = super::read_optional_uuid(row, 4)?.map(CharacterId::from_uuid);
                    let persona = super::read_optional_uuid(row, 5)?.map(PersonaId::from_uuid);
                    let speaker = super::read_optional_uuid(row, 9)?.map(CharacterId::from_uuid);
                    let last_message =
                        read_last_message(&id, row.get(6)?, row.get(7)?, row.get(8)?, speaker);
                    Ok(SessionListEntry {
                        id,
                        name,
                        character,
                        persona,
                        cast: Vec::new(),
                        message_count: message_count as usize,
                        updated_at,
                        last_message,
                    })
                })
                .map_err(query_error("failed to query sessions"))?;

            let mut entries = rows
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(query_error("failed to read session row"))?;
            let mut casts = load_group_casts(&self.conn)?;
            for entry in &mut entries {
                entry.cast = casts.remove(&entry.id).unwrap_or_default();
            }
            tracing::debug!(session_count = entries.len(), "db.session.list");
            Ok(entries)
        })
    }

    pub fn delete_session(&self, id: &str) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.delete", session_id = id ; {
            let affected = self.conn
                .execute("DELETE FROM sessions WHERE id = ?1", params![id])
                .map_err(query_error("failed to delete session"))?;
            tracing::debug!(session_id = id, affected = affected, "db.session.delete");
            if affected == 0 {
                return Err(DbError::SessionNotFound { id: id.to_owned() });
            }
            Ok(())
        })
    }

    /// Sets the name the user chose for the session, which saves never overwrite and which takes
    /// the place of the derived name in listings and searches. Leaves the activity time alone.
    pub fn rename_session(&self, id: &str, name: &str) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.rename", session_id = id ; {
            let affected = self.conn
                .execute(
                    "UPDATE sessions SET custom_name = ?1 WHERE id = ?2",
                    params![name, id],
                )
                .map_err(query_error("failed to rename session"))?;
            if affected == 0 {
                return Err(DbError::SessionNotFound { id: id.to_owned() });
            }
            Ok(())
        })
    }

    pub fn upsert_message(&mut self, session_id: &str, node: &Node) -> Result<()> {
        let node_id = node.id;
        let role = node.message.role.to_string();
        let content_bytes = node.message.content.len();
        adamantine_core::timed_result!(
            tracing::Level::INFO,
            "db.message.upsert",
            session_id = session_id,
            node_id = node_id,
            role = role,
            content_bytes = content_bytes
            ; {
                let tx = begin_write(&mut self.conn)?;
                replace_message(&tx, session_id, node)?;
                tx.commit().map_err(query_error("failed to commit upsert_message"))?;
                Ok(())
            }
        )
    }

    /// Stores `node`, makes it the preferred child of its parent, and makes it the session head, as
    /// one transaction so that a failure in any step leaves the session as it was. Errors with
    /// [`DbError::MessageIdTaken`] when another writer stored a message under `node.id` since the
    /// caller read the session, so the message stored there is never overwritten.
    pub fn append_node(&mut self, session_id: &str, node: &Node) -> Result<()> {
        self.append_nodes(session_id, std::slice::from_ref(node))
    }

    /// Stores `nodes` in order, each a child of the node before it (the first a child of a stored
    /// node), makes each the preferred child of its parent, and makes the last the session head, as
    /// one transaction so that a failure in any step stores none of them. Errors with
    /// [`DbError::MessageIdTaken`] when a message is already stored under the id of any of them.
    pub fn append_nodes(&mut self, session_id: &str, nodes: &[Node]) -> Result<()> {
        let tx = begin_write(&mut self.conn)?;
        write_appended(&tx, session_id, nodes)?;
        tx.commit()
            .map_err(query_error("failed to commit append_nodes"))
    }

    /// Stores `nodes` as [`Self::append_nodes`] does and, in the same transaction, `changes`. All
    /// or nothing, and nothing else of the session is written, so what another connection stored
    /// since the caller read the session is kept. Errors as [`Self::append_nodes`] does, and with
    /// [`DbError::SessionNotFound`] when no such session exists.
    pub fn append_turn(
        &mut self,
        session_id: &str,
        changes: &SessionChanges,
        nodes: &[Node],
    ) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.session.append_turn", session_id = session_id, node_count = nodes.len() ; {
            let tx = begin_write(&mut self.conn)?;
            let affected = tx
                .execute(
                    "UPDATE sessions SET persona_id = COALESCE(?2, persona_id),
                            scenario = COALESCE(?3, scenario)
                     WHERE id = ?1",
                    params![
                        session_id,
                        changes.persona.as_ref().map(PersonaId::to_string),
                        changes.scenario,
                    ],
                )
                .map_err(query_error(format_args!(
                    "failed to store the changes to session {session_id}"
                )))?;
            if affected == 0 {
                return Err(DbError::SessionNotFound {
                    id: session_id.to_owned(),
                });
            }
            write_appended(&tx, session_id, nodes)?;
            tx.commit().map_err(query_error("failed to commit append_turn"))
        })
    }

    /// Stores `nodes` as [`Self::append_nodes`] does and, in the same transaction, applies `change`
    /// to the group's action values as they are stored at that moment, so a cast edit made since
    /// the change was decided is kept. All or nothing. Errors as [`Self::append_nodes`] does.
    pub fn append_nodes_changing_action_values(
        &mut self,
        session_id: &str,
        nodes: &[Node],
        change: &ActionValueChange,
    ) -> Result<()> {
        let tx = begin_write(&mut self.conn)?;
        write_appended(&tx, session_id, nodes)?;
        let mut cast = load_session_characters(&tx, session_id, None)?;
        change.apply(&mut cast);
        for member in &cast {
            tx.execute(
                "UPDATE session_characters SET action_points = ?3
                 WHERE session_id = ?1 AND character_id = ?2",
                params![
                    session_id,
                    member.id.to_string(),
                    member.action_points as f64
                ],
            )
            .map_err(query_error(format_args!(
                "failed to store the action value of {}",
                member.id
            )))?;
        }
        tx.commit().map_err(query_error(
            "failed to commit append_nodes_changing_action_values",
        ))
    }

    /// Stores `message` as node `id` between `parent` and the parent's children, all or nothing:
    /// the children move under it, it becomes the branch the parent follows, and it follows the
    /// branch the parent followed. The head stays. Errors with [`DbError::MessageNotFound`] when
    /// `parent` is not stored, and with [`DbError::Query`] when `id` is taken or the database
    /// cannot be written.
    pub fn splice_message(
        &mut self,
        session_id: &str,
        id: NodeId,
        parent: NodeId,
        message: &Message,
    ) -> Result<()> {
        let tx = begin_write(&mut self.conn)?;
        let inserted = tx
            .execute(
                "INSERT INTO messages (id, session_id, parent_id, preferred_child_id, role, content, timestamp, thought_seconds, speaker_id, pre_turn_action_points)
                 SELECT ?1, ?2, ?3, preferred_child_id, ?4, ?5, ?6, ?7, ?8, ?9
                 FROM messages WHERE session_id = ?2 AND id = ?3",
                params![
                    id as i64,
                    session_id,
                    parent as i64,
                    message.role.to_string(),
                    message.content,
                    message.timestamp,
                    message.thought_seconds.map(i64::from),
                    message.speaker.as_ref().map(CharacterId::to_string),
                    message.pre_turn_action_points,
                ],
            )
            .map_err(query_error("failed to insert the spliced message"))?;
        if inserted == 0 {
            return Err(DbError::MessageNotFound {
                session_id: session_id.to_owned(),
                node_id: parent,
            });
        }
        tx.execute(
            "UPDATE messages SET parent_id = ?1 WHERE session_id = ?2 AND parent_id = ?3 AND id != ?1",
            params![id as i64, session_id, parent as i64],
        )
        .map_err(query_error("failed to move children under the spliced message"))?;
        update_preferred_child(&tx, session_id, parent, id)?;
        tx.commit()
            .map_err(query_error("failed to commit splice_message"))
    }

    /// Makes `head` the session head and records each (parent, child) pair of `choices` as the
    /// branch the parent last followed, all or nothing.
    pub fn select_branch(
        &mut self,
        session_id: &str,
        choices: &[(NodeId, NodeId)],
        head: NodeId,
    ) -> Result<()> {
        let tx = begin_write(&mut self.conn)?;
        for &(parent, child) in choices {
            update_preferred_child(&tx, session_id, parent, child)?;
        }
        update_head(&tx, session_id, Some(head))?;
        tx.commit()
            .map_err(query_error("failed to commit select_branch"))
    }

    pub fn session_exists(&self, id: &str) -> Result<bool> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(query_error("failed to check session existence"))?;
        tracing::debug!(
            session_id = id,
            result = "ok",
            found = count > 0,
            "db.session.exists"
        );
        Ok(count > 0)
    }

    pub fn session_ids_matching_name(&self, substring: &str) -> Result<Vec<String>> {
        let escaped = substring
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM sessions \
                 WHERE (display_name LIKE '%' || ?1 || '%' ESCAPE '\\' COLLATE NOCASE) \
                    OR (custom_name LIKE '%' || ?1 || '%' ESCAPE '\\' COLLATE NOCASE) \
                 ORDER BY id",
            )
            .map_err(query_error("failed to prepare session lookup"))?;
        let rows = stmt
            .query_map(params![escaped], |row| row.get::<_, String>(0))
            .map_err(query_error("failed to execute session lookup"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(DbError::Sqlite)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use crate::db::FileSummaryStatus;
    use adamantine_core::character::CharacterId;
    use adamantine_core::session::{Message, MessageTree, Node, Role, Session};

    use super::*;
    use crate::db::test_rows::{character, persona, store_characters, store_personas};

    /// The World books every test database holds, which the test sessions attach.
    const BOOK_ONE: Uuid = uuid::uuid!("6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a01");
    const BOOK_TWO: Uuid = uuid::uuid!("6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a02");

    fn setup_db() -> Database {
        let db = Database::in_memory();
        store_characters(
            db.conn(),
            &[
                "TestChar",
                "OtherChar",
                "ada",
                "bob",
                "alice",
                "charlie",
                "bram",
                "legacy",
            ],
        );
        store_personas(db.conn(), &["TestUser", "charles", "me"]);
        for (id, name) in [(BOOK_ONE, "one"), (BOOK_TWO, "two")] {
            db.conn()
                .execute(
                    "INSERT INTO worldbooks (id, name, name_key, entries, created_at, updated_at)
                 VALUES (?1, ?2, ?2, '[]', 'now', 'now')",
                    params![id.to_string(), name],
                )
                .unwrap();
        }
        db
    }

    fn make_session_with_messages() -> Session {
        let nodes = vec![
            Node {
                id: 0,
                parent: None,
                children: vec![1],
                message: Message {
                    role: Role::User,
                    content: "Hello".to_owned(),
                    timestamp: "2026-01-01T00:00:00Z".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
            Node {
                id: 1,
                parent: Some(0),
                children: vec![],
                message: Message {
                    role: Role::Assistant,
                    content: "Hi there!".to_owned(),
                    timestamp: "2026-01-01T00:00:01Z".to_owned(),
                    thought_seconds: Some(7),
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
        ];
        let tree = MessageTree::from_parts(nodes, Some(1), HashMap::new());
        Session {
            tree,
            model: Some("test-model".to_owned()),
            character: Some(character("TestChar")),
            worldbooks: vec![BOOK_TWO, BOOK_ONE],
            persona: Some(persona("TestUser")),
            scenario: None,
            characters: Vec::new(),
            chat_mode: adamantine_core::group_chat::ChatMode::default(),
            author_note: None,
        }
    }

    #[test]
    fn negative_thought_seconds_in_row_loads_as_none() {
        let mut db = setup_db();
        let session = make_session_with_messages();
        db.insert_session("sess-neg", &session).unwrap();

        db.conn()
            .execute(
                "UPDATE messages SET thought_seconds = -1 WHERE session_id = 'sess-neg' AND id = 1",
                [],
            )
            .unwrap();

        let loaded = db.load_session("sess-neg").unwrap();
        let node1 = loaded.tree.node(1).unwrap();
        assert_eq!(node1.message.thought_seconds, None);
    }

    fn reply_node(parent: NodeId) -> Node {
        Node {
            id: 2,
            parent: Some(parent),
            children: Vec::new(),
            message: Message {
                role: Role::Assistant,
                content: "Second answer".to_owned(),
                timestamp: "2026-01-01T00:00:02Z".to_owned(),
                thought_seconds: None,
                speaker: None,
                pre_turn_action_points: None,
            },
        }
    }

    /// The rows `table` holds for the session whose id is in `key`, in the order `order` gives,
    /// each as its columns the way SQLite prints them, but for the columns in `own`.
    fn inherited_columns(
        db: &Database,
        table: &str,
        key: &str,
        id: &str,
        order: &str,
        own: &[&str],
    ) -> Vec<Vec<(String, String)>> {
        let columns: Vec<String> = db
            .conn()
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .unwrap()
            .query_map([table], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let columns: Vec<String> = columns
            .into_iter()
            .filter(|column| !own.contains(&column.as_str()))
            .collect();
        let quoted: Vec<String> = columns
            .iter()
            .map(|column| format!("quote({column})"))
            .collect();
        db.conn()
            .prepare(&format!(
                "SELECT {} FROM {table} WHERE {key} = ?1 ORDER BY {order}",
                quoted.join(", ")
            ))
            .unwrap()
            .query_map([id], |row| {
                columns
                    .iter()
                    .enumerate()
                    .map(|(position, column)| Ok((column.clone(), row.get(position)?)))
                    .collect()
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_fork_inherits_every_column_that_does_not_describe_the_one_session() {
        let mut db = setup_db();
        db.insert_session("source", &make_session_with_messages())
            .unwrap();
        db.conn()
            .execute_batch(
                "INSERT INTO sampling_presets
             SELECT 'other-preset', 'Other', 'other', temperature, top_k, top_p, min_p,
                    repeat_last_n, repeat_penalty, max_tokens
             FROM sampling_presets;
             UPDATE sessions SET sampling_preset_id = 'other-preset', scenario = 'A cave.',
                    chat_mode = 'directed', author_note = 'Terse.', author_note_depth = 2,
                    author_note_at_top = 1;
             UPDATE messages SET thought_seconds = 3,
                    speaker_id = (SELECT id FROM characters WHERE name = 'ada'),
                    pre_turn_action_points = '{\"ada\":1.5}';
             INSERT INTO session_characters
                    (session_id, character_id, attach_index, talkativeness, action_points)
             SELECT 'source', id, CASE name WHEN 'ada' THEN 0 ELSE 1 END,
                    CASE name WHEN 'ada' THEN 0.8 ELSE 0.2 END,
                    CASE name WHEN 'ada' THEN 1.5 ELSE 2.5 END
             FROM characters WHERE name IN ('ada', 'bram');",
            )
            .unwrap();

        db.fork_session("source", "fork", 1, str::to_owned).unwrap();

        // The columns left out of each table are the ones that say which row it is and where it
        // sits. A new column belongs there only if a fork must not copy it.
        for (table, key, order, own) in [
            (
                "sessions",
                "id",
                "id",
                &["id", "custom_name", "head_id", "created_at", "updated_at"][..],
            ),
            (
                "messages",
                "session_id",
                "id",
                &["id", "session_id", "parent_id", "preferred_child_id"][..],
            ),
            (
                "session_characters",
                "session_id",
                "attach_index",
                &["session_id"][..],
            ),
            (
                "session_worldbooks",
                "session_id",
                "worldbook_id",
                &["session_id"][..],
            ),
        ] {
            let inherited = inherited_columns(&db, table, key, "source", order, own);
            assert!(!inherited.is_empty(), "{table} has no row to check");
            assert!(
                inherited.iter().flatten().all(|(_, value)| value != "NULL"),
                "give every column of {table} a value, or its copy goes unchecked: {inherited:?}"
            );
            assert_eq!(
                inherited_columns(&db, table, key, "fork", order, own),
                inherited,
                "{table}"
            );
        }
    }

    #[test]
    fn a_fork_gets_the_resolved_file_summaries_of_the_file_snapshots_it_copies() {
        use adamantine_core::files::{build_snapshot_body, content_hash_hex};

        let mut db = setup_db();
        let mut session = Session::default();
        let snapshot = |name: &str| Message::new(Role::System, build_snapshot_body(name, name));
        let done = session.tree.push(None, snapshot("done.txt"));
        let failed = session.tree.push(Some(done), snapshot("failed.txt"));
        let pending = session.tree.push(Some(failed), snapshot("pending.txt"));
        let leaf = session.tree.push(
            Some(pending),
            Message::new(Role::User, "Read these".to_owned()),
        );
        session.tree.push(Some(pending), snapshot("elsewhere.txt"));
        db.insert_session("source", &session).unwrap();
        let hash = |name: &str| content_hash_hex(name.as_bytes());
        for name in ["done.txt", "failed.txt", "pending.txt", "elsewhere.txt"] {
            db.insert_pending_file_summary("source", &hash(name), name)
                .unwrap();
        }
        db.set_file_summary_done("source", &hash("done.txt"), "A summary")
            .unwrap();
        db.set_file_summary_done("source", &hash("elsewhere.txt"), "Another")
            .unwrap();
        db.set_file_summary_failed("source", &hash("failed.txt"), "Too large to summarize")
            .unwrap();

        db.fork_session("source", "fork", leaf, str::to_owned)
            .unwrap();

        let copied = |name: &str| {
            db.file_summary("fork", &hash(name))
                .unwrap()
                .map(|row| (row.status, row.summary))
        };
        assert_eq!(
            copied("done.txt"),
            Some((FileSummaryStatus::Done, "A summary".to_owned()))
        );
        assert_eq!(
            copied("failed.txt"),
            Some((
                FileSummaryStatus::Failed,
                "Too large to summarize".to_owned()
            ))
        );
        assert_eq!(
            copied("pending.txt"),
            None,
            "nothing in the fork resolves it"
        );
        assert_eq!(copied("elsewhere.txt"), None, "the fork holds no such file");
    }

    #[test]
    fn a_fork_keeps_the_world_books_of_the_original_in_their_order() {
        let mut db = setup_db();
        db.insert_session("source", &make_session_with_messages())
            .unwrap();

        db.fork_session("source", "fork", 1, str::to_owned).unwrap();

        assert_eq!(
            db.load_session("fork").unwrap().worldbooks,
            [BOOK_TWO, BOOK_ONE]
        );
    }

    #[test]
    fn a_world_book_is_attached_and_detached_without_touching_the_rest() {
        let mut db = setup_db();
        db.insert_session("s", &make_session_with_messages())
            .unwrap();
        assert_eq!(db.session_worldbooks("s").unwrap(), [BOOK_TWO, BOOK_ONE]);

        db.set_session_worldbook("s", BOOK_TWO, false).unwrap();
        db.set_session_worldbook("s", BOOK_TWO, false).unwrap();
        assert_eq!(db.session_worldbooks("s").unwrap(), [BOOK_ONE]);
        db.set_session_worldbook("s", BOOK_TWO, true).unwrap();
        db.set_session_worldbook("s", BOOK_ONE, true).unwrap();
        assert_eq!(db.session_worldbooks("s").unwrap(), [BOOK_ONE, BOOK_TWO]);

        let missing = Uuid::nil();
        assert!(matches!(
            db.set_session_worldbook("s", missing, true),
            Err(DbError::WorldbookNotFound { id }) if id == missing
        ));
        assert!(matches!(
            db.set_session_worldbook("gone", BOOK_ONE, true),
            Err(DbError::SessionNotFound { .. })
        ));
        assert!(matches!(
            db.session_worldbooks("gone"),
            Err(DbError::SessionNotFound { .. })
        ));
    }

    #[test]
    fn a_fork_that_fails_part_way_stores_nothing() {
        let mut db = setup_db();
        db.insert_session("source", &make_session_with_messages())
            .unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_worldbooks BEFORE INSERT ON session_worldbooks
             BEGIN SELECT RAISE(ABORT, 'injected worldbook failure'); END;",
            )
            .unwrap();

        let error = db
            .fork_session("source", "fork", 1, str::to_owned)
            .unwrap_err();

        assert!(
            std::error::Error::source(&error)
                .unwrap()
                .to_string()
                .contains("injected"),
            "{error}"
        );
        assert!(!db.session_exists("fork").unwrap());
        let copied: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = 'fork'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(copied, 0);
    }

    #[test]
    fn append_node_stores_the_node_the_branch_choice_and_the_head_together() {
        let mut db = setup_db();
        db.insert_session("sess-append", &make_session_with_messages())
            .unwrap();

        db.append_node("sess-append", &reply_node(0)).unwrap();

        let loaded = db.load_session("sess-append").unwrap();
        assert_eq!(loaded.tree.head(), Some(2));
        assert_eq!(
            loaded.tree.node(2).unwrap().message.content,
            "Second answer"
        );
        assert_eq!(loaded.tree.node(0).unwrap().children, vec![1, 2]);
    }

    #[test]
    fn append_node_failing_on_the_head_leaves_no_node_and_no_branch_choice() {
        let mut db = setup_db();
        db.insert_session("sess-append", &make_session_with_messages())
            .unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_head BEFORE UPDATE OF head_id ON sessions
             BEGIN SELECT RAISE(ABORT, 'injected head failure'); END;",
            )
            .unwrap();

        let preferred_child = |db: &Database| -> Option<i64> {
            db.conn().query_row(
                "SELECT preferred_child_id FROM messages WHERE session_id = 'sess-append' AND id = 0",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        let before = preferred_child(&db);

        let error = db.append_node("sess-append", &reply_node(0)).unwrap_err();

        assert!(error.to_string().contains("head"), "{error}");
        let loaded = db.load_session("sess-append").unwrap();
        assert_eq!(loaded.tree.head(), Some(1));
        assert_eq!(loaded.tree.node_count(), 2);
        assert_eq!(loaded.tree.node(0).unwrap().children, vec![1]);
        assert_eq!(
            preferred_child(&db),
            before,
            "the parent's branch choice is not moved to the node that was rolled back"
        );
    }

    #[test]
    fn append_node_refuses_an_id_already_taken_and_leaves_its_message() {
        let mut db = setup_db();
        db.insert_session("sess-append", &make_session_with_messages())
            .unwrap();
        let taken = Node {
            id: 1,
            ..reply_node(0)
        };

        let error = db.append_node("sess-append", &taken).unwrap_err();

        assert!(
            matches!(
                &error,
                DbError::MessageIdTaken { session_id, node_id: 1 } if session_id == "sess-append"
            ),
            "{error:?}"
        );
        let loaded = db.load_session("sess-append").unwrap();
        assert_eq!(loaded.tree.node_count(), 2);
        assert_eq!(loaded.tree.head(), Some(1));
        assert_eq!(loaded.tree.node(1).unwrap().message.content, "Hi there!");
    }

    #[test]
    fn append_nodes_stores_a_chain_whose_last_node_is_the_head() {
        let mut db = setup_db();
        db.insert_session("sess-append", &make_session_with_messages())
            .unwrap();
        let file = Node {
            id: 2,
            parent: Some(1),
            children: Vec::new(),
            message: Message::new(Role::System, "a file".to_owned()),
        };
        let question = Node {
            id: 3,
            parent: Some(2),
            children: Vec::new(),
            message: Message::new(Role::User, "About the file".to_owned()),
        };

        db.append_nodes("sess-append", &[file, question]).unwrap();

        let loaded = db.load_session("sess-append").unwrap();
        assert_eq!(loaded.tree.head(), Some(3));
        assert_eq!(loaded.tree.node(1).unwrap().children, vec![2]);
        assert_eq!(loaded.tree.node(2).unwrap().children, vec![3]);
        assert_eq!(loaded.tree.current_branch_ids(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn append_nodes_refused_part_way_stores_none_of_the_chain() {
        let mut db = setup_db();
        db.insert_session("sess-append", &make_session_with_messages())
            .unwrap();
        let file = Node {
            id: 2,
            parent: Some(1),
            children: Vec::new(),
            message: Message::new(Role::System, "a file".to_owned()),
        };
        let taken = Node {
            id: 1,
            parent: Some(2),
            children: Vec::new(),
            message: Message::new(Role::User, "About the file".to_owned()),
        };

        let error = db.append_nodes("sess-append", &[file, taken]).unwrap_err();

        assert!(
            matches!(error, DbError::MessageIdTaken { node_id: 1, .. }),
            "{error:?}"
        );
        let loaded = db.load_session("sess-append").unwrap();
        assert_eq!(loaded.tree.node_count(), 2);
        assert_eq!(loaded.tree.head(), Some(1));
        assert_eq!(loaded.tree.node(1).unwrap().message.content, "Hi there!");
    }

    #[test]
    fn append_turn_adds_rows_and_rewrites_none() {
        let mut db = setup_db();
        stored_group(&mut db);
        db.append_nodes("group", &[reply_node(0)]).unwrap();
        db.rename_session("group", "Planning").unwrap();
        db.insert_pending_file_summary("group", "hash", "a.md")
            .unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER keep_messages BEFORE DELETE ON messages
                 BEGIN SELECT RAISE(ABORT, 'a message row was deleted'); END;
                 CREATE TRIGGER keep_books BEFORE DELETE ON session_worldbooks
                 BEGIN SELECT RAISE(ABORT, 'a World book row was deleted'); END;
                 CREATE TRIGGER keep_cast BEFORE DELETE ON session_characters
                 BEGIN SELECT RAISE(ABORT, 'a cast row was deleted'); END;",
            )
            .unwrap();
        let stored = |db: &Database| {
            [
                (
                    "sessions",
                    "id",
                    &["head_id", "updated_at", "persona_id", "scenario"][..],
                ),
                ("messages", "session_id", &[][..]),
                ("session_worldbooks", "session_id", &[][..]),
                ("session_characters", "session_id", &[][..]),
                ("file_summaries", "session_id", &[][..]),
            ]
            .map(|(table, key, changed)| {
                inherited_columns(db, table, key, "group", "rowid", changed)
            })
        };
        let before = stored(&db);
        let changes = SessionChanges {
            persona: None,
            scenario: Some("A cave.".to_owned()),
        };
        let question = Node {
            id: 3,
            parent: None,
            children: Vec::new(),
            message: Message::new(Role::User, "Anew".to_owned()),
        };

        db.append_turn("group", &changes, &[question]).unwrap();

        let mut after = stored(&db);
        assert_eq!(after[1].len(), 4);
        after[1].pop();
        assert_eq!(after, before);
        let session = db.load_session("group").unwrap();
        assert_eq!(session.tree.head(), Some(3));
        assert_eq!(session.persona, Some(persona("TestUser")));
        assert_eq!(session.scenario.as_deref(), Some("A cave."));
    }

    /// A stored group of Alice (talkativeness 0.5, action value 1.5) and Bob (0.25, 2.5) whose
    /// branch is `make_session_with_messages`'s.
    fn stored_group(db: &mut Database) {
        use adamantine_core::group_chat::CharacterAttachment;
        let member = |name: &str, talkativeness, action_points| CharacterAttachment {
            id: character(name),
            talkativeness,
            action_points,
        };
        let session = Session {
            characters: vec![member("alice", 0.5, 1.5), member("bob", 0.25, 2.5)],
            ..make_session_with_messages()
        };
        db.insert_session("group", &session).unwrap();
    }

    #[test]
    fn the_cast_read_holds_the_group_settings_and_no_messages() {
        let mut db = setup_db();
        stored_group(&mut db);
        db.replace_session_cast("group", ChatMode::Directed, Some("Rain."), |cast| {
            cast.to_vec()
        })
        .unwrap();

        let cast = db.load_session_cast("group").unwrap();

        assert_eq!(cast.chat_mode, ChatMode::Directed);
        assert_eq!(cast.scenario.as_deref(), Some("Rain."));
        assert_eq!(cast.characters.len(), 2);
        assert_eq!(cast.tree.node_count(), 0);
    }

    fn action_values(db: &Database) -> Vec<f32> {
        let loaded = db.load_session("group").unwrap();
        loaded.characters.iter().map(|m| m.action_points).collect()
    }

    #[test]
    fn a_turn_stored_with_its_reply_changes_the_stored_action_values() {
        use adamantine_core::group_chat::ActionValueChange;
        let mut db = setup_db();
        stored_group(&mut db);
        // Bob's action value changed after the turn was chosen: the change applies to it as stored.
        db.conn()
            .execute(
                "UPDATE session_characters SET action_points = 3.5 WHERE character_id = ?1",
                params![character("bob").to_string()],
            )
            .unwrap();

        db.append_nodes_changing_action_values(
            "group",
            &[reply_node(1)],
            &ActionValueChange::Turn {
                speaker: character("alice"),
                elapsed: 1.5,
            },
        )
        .unwrap();

        assert_eq!(action_values(&db), [2.0, 2.0]);
        let loaded = db.load_session("group").unwrap();
        assert_eq!(loaded.tree.head(), Some(2));
    }

    #[test]
    fn a_change_whose_messages_are_refused_changes_no_action_value() {
        use adamantine_core::group_chat::ActionValueChange;
        let mut db = setup_db();
        stored_group(&mut db);
        let taken = Node {
            id: 1,
            ..reply_node(1)
        };

        let error = db
            .append_nodes_changing_action_values("group", &[taken], &ActionValueChange::Renormalise)
            .unwrap_err();

        assert!(matches!(error, DbError::MessageIdTaken { .. }), "{error:?}");
        assert_eq!(action_values(&db), [1.5, 2.5]);
    }

    fn branching_session(db: &mut Database) {
        db.insert_session("sess-branch", &make_session_with_messages())
            .unwrap();
        db.append_node("sess-branch", &reply_node(0)).unwrap();
    }

    #[test]
    fn select_branch_stores_the_branch_choices_and_the_head_together() {
        let mut db = setup_db();
        branching_session(&mut db);

        db.select_branch("sess-branch", &[(0, 1)], 1).unwrap();

        let loaded = db.load_session("sess-branch").unwrap();
        assert_eq!(loaded.tree.head(), Some(1));
        assert_eq!(loaded.tree.preferred_child_map().get(&0), Some(&1));
        assert_eq!(loaded.tree.node_count(), 3, "no node is added or removed");
    }

    #[test]
    fn select_branch_failing_on_the_head_leaves_the_branch_choices_as_they_were() {
        let mut db = setup_db();
        branching_session(&mut db);
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_head BEFORE UPDATE OF head_id ON sessions
             BEGIN SELECT RAISE(ABORT, 'injected head failure'); END;",
            )
            .unwrap();

        let error = db.select_branch("sess-branch", &[(0, 1)], 1).unwrap_err();

        assert!(error.to_string().contains("head"), "{error}");
        let loaded = db.load_session("sess-branch").unwrap();
        assert_eq!(loaded.tree.head(), Some(2));
        assert_eq!(loaded.tree.preferred_child_map().get(&0), Some(&2));
    }

    #[test]
    fn session_round_trip() {
        let mut db = setup_db();
        let session = make_session_with_messages();

        db.insert_session("sess-1", &session).unwrap();
        let loaded = db.load_session("sess-1").unwrap();

        assert_eq!(loaded.model, session.model);
        assert_eq!(loaded.character, session.character);
        assert_eq!(loaded.persona, session.persona);
        assert_eq!(loaded.worldbooks, session.worldbooks);
        assert_eq!(loaded.author_note, None);
        assert_eq!(loaded.tree.head(), Some(1));
        assert_eq!(loaded.tree.node_count(), 2);

        let node0 = loaded.tree.node(0).unwrap();
        assert_eq!(node0.message.content, "Hello");
        assert_eq!(node0.message.role, Role::User);
        assert_eq!(node0.parent, None);
        assert_eq!(node0.children, vec![1]);

        let node1 = loaded.tree.node(1).unwrap();
        assert_eq!(node1.message.content, "Hi there!");
        assert_eq!(node1.message.role, Role::Assistant);
        assert_eq!(node1.parent, Some(0));
        assert_eq!(node1.message.thought_seconds, Some(7));
    }

    #[test]
    fn branching_tree_round_trip() {
        let mut db = setup_db();

        let mut preferred_child = HashMap::new();
        preferred_child.insert(0usize, 2usize);

        let nodes = vec![
            Node {
                id: 0,
                parent: None,
                children: vec![1, 2],
                message: Message {
                    role: Role::User,
                    content: "Hello".to_owned(),
                    timestamp: "2026-01-01T00:00:00Z".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
            Node {
                id: 1,
                parent: Some(0),
                children: vec![],
                message: Message {
                    role: Role::Assistant,
                    content: "Response A".to_owned(),
                    timestamp: "2026-01-01T00:00:01Z".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
            Node {
                id: 2,
                parent: Some(0),
                children: vec![3],
                message: Message {
                    role: Role::Assistant,
                    content: "Response B".to_owned(),
                    timestamp: "2026-01-01T00:00:02Z".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
            Node {
                id: 3,
                parent: Some(2),
                children: vec![],
                message: Message {
                    role: Role::User,
                    content: "Follow up".to_owned(),
                    timestamp: "2026-01-01T00:00:03Z".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
        ];

        let tree = MessageTree::from_parts(nodes, Some(3), preferred_child);
        let session = Session {
            tree,
            model: None,
            character: None,
            worldbooks: vec![],
            persona: None,
            scenario: None,
            characters: Vec::new(),
            chat_mode: adamantine_core::group_chat::ChatMode::default(),
            author_note: None,
        };

        db.insert_session("branching", &session).unwrap();
        let loaded = db.load_session("branching").unwrap();

        assert_eq!(loaded.tree.head(), Some(3));
        assert_eq!(loaded.tree.node_count(), 4);

        let root = loaded.tree.node(0).unwrap();
        assert_eq!(root.children.len(), 2);
        assert!(root.children.contains(&1));
        assert!(root.children.contains(&2));

        let node2 = loaded.tree.node(2).unwrap();
        assert_eq!(node2.children, vec![3]);
        assert_eq!(node2.parent, Some(0));

        assert_eq!(loaded.tree.preferred_child_map().get(&0), Some(&2),);
    }

    #[test]
    fn list_sessions_ordering_and_fields() {
        let mut db = setup_db();

        let session1 = make_session_with_messages();
        db.insert_session("sess-1", &session1).unwrap();

        let session2 = Session {
            tree: MessageTree::new(),
            model: None,
            character: None,
            worldbooks: vec![],
            persona: None,
            scenario: None,
            characters: Vec::new(),
            chat_mode: adamantine_core::group_chat::ChatMode::default(),
            author_note: None,
        };
        db.insert_session("sess-2", &session2).unwrap();

        db.conn()
            .execute(
                "UPDATE sessions SET updated_at = ?1 WHERE id = 'sess-1'",
                params!["2026-01-01T00:00:00Z"],
            )
            .unwrap();
        db.conn()
            .execute(
                "UPDATE sessions SET updated_at = ?1 WHERE id = 'sess-2'",
                params!["2026-01-02T00:00:00Z"],
            )
            .unwrap();

        let entries = db.list_sessions().unwrap();

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "sess-2");
        assert_eq!(entries[0].name, "Assistant");
        assert_eq!(entries[0].message_count, 0);
        assert_eq!(entries[0].updated_at, "2026-01-02T00:00:00Z");

        assert_eq!(entries[1].id, "sess-1");
        assert_eq!(entries[1].name, "TestChar");
        assert_eq!(entries[1].message_count, 2);
        assert_eq!(entries[1].updated_at, "2026-01-01T00:00:00Z");
    }

    fn blank_session() -> Session {
        Session::default()
    }

    #[test]
    fn list_sessions_reports_the_solo_character() {
        let mut db = setup_db();
        db.insert_session("solo", &make_session_with_messages())
            .unwrap();
        db.insert_session("blank", &blank_session()).unwrap();

        let entries = db.list_sessions().unwrap();

        let character_of = |id: &str| {
            entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap()
                .character
                .clone()
        };
        assert_eq!(character_of("solo").as_ref(), Some(&character("TestChar")));
        assert_eq!(character_of("blank"), None);
    }

    #[test]
    fn list_sessions_reports_the_last_message_of_the_visible_branch_and_the_persona() {
        let mut db = setup_db();
        let mut session = make_session_with_messages();
        session.persona = Some(persona("charles"));
        db.insert_session("talked", &session).unwrap();
        db.insert_session("blank", &blank_session()).unwrap();
        // The newest message is not the last one once the session moves back off it.
        db.update_head("talked", Some(0)).unwrap();

        let entries = db.list_sessions().unwrap();

        let entry = |id: &str| entries.iter().find(|entry| entry.id == id).unwrap();
        assert_eq!(
            entry("talked").last_message,
            Some(LastMessage {
                role: Role::User,
                content: "Hello".to_owned(),
                timestamp: "2026-01-01T00:00:00Z".to_owned(),
                speaker: None,
            })
        );
        assert_eq!(entry("talked").persona.as_ref(), Some(&persona("charles")));
        assert_eq!(entry("talked").message_count, 2);
        assert_eq!(entry("blank").last_message, None);
        assert_eq!(entry("blank").persona, None);
    }

    #[test]
    fn list_sessions_puts_the_latest_insert_first_within_one_second() {
        let mut db = setup_db();
        for id in ["first", "second", "third"] {
            db.insert_session(id, &blank_session()).unwrap();
        }
        db.conn()
            .execute(
                "UPDATE sessions SET updated_at = '2026-01-01T00:00:00Z'",
                [],
            )
            .unwrap();

        let ids: Vec<String> = db
            .list_sessions()
            .unwrap()
            .into_iter()
            .map(|entry| entry.id)
            .collect();

        assert_eq!(ids, ["third", "second", "first"]);
    }

    #[test]
    fn a_renamed_session_keeps_its_name_across_saves() {
        let mut db = setup_db();
        let mut session = make_session_with_messages();
        db.insert_session("sess", &session).unwrap();
        db.rename_session("sess", "Planning").unwrap();

        session.character = Some(character("OtherChar"));
        db.save_session("sess", &session).unwrap();

        let entry = db.list_sessions().unwrap().remove(0);
        assert_eq!(entry.name, "Planning");
        assert_eq!(entry.character.as_ref(), Some(&character("OtherChar")));
    }

    #[test]
    fn an_unrenamed_session_still_follows_its_character() {
        let mut db = setup_db();
        let mut session = make_session_with_messages();
        db.insert_session("sess", &session).unwrap();

        session.character = Some(character("OtherChar"));
        db.save_session("sess", &session).unwrap();

        assert_eq!(db.list_sessions().unwrap()[0].name, "OtherChar");
    }

    #[test]
    fn name_lookup_matches_the_custom_and_the_derived_name() {
        let mut db = setup_db();
        db.insert_session("sess", &make_session_with_messages())
            .unwrap();
        db.rename_session("sess", "Planning").unwrap();

        assert_eq!(db.session_ids_matching_name("plann").unwrap(), ["sess"]);
        assert_eq!(db.session_ids_matching_name("testchar").unwrap(), ["sess"]);
        assert!(db.session_ids_matching_name("nothing").unwrap().is_empty());
    }

    #[test]
    fn rename_session_sets_the_name_and_keeps_the_activity_time() {
        let mut db = setup_db();
        db.insert_session("sess", &blank_session()).unwrap();
        db.conn()
            .execute(
                "UPDATE sessions SET updated_at = '2026-01-01T00:00:00Z'",
                [],
            )
            .unwrap();

        db.rename_session("sess", "Planning").unwrap();

        let entry = db.list_sessions().unwrap().remove(0);
        assert_eq!(entry.name, "Planning");
        assert_eq!(entry.updated_at, "2026-01-01T00:00:00Z");
    }

    #[test]
    fn rename_session_reports_a_missing_session() {
        let db = setup_db();

        let error = db.rename_session("nope", "Planning").unwrap_err();

        assert!(matches!(error, DbError::SessionNotFound { id } if id == "nope"));
    }

    fn binding(stored: &str, name: &str) -> CharacterBinding {
        CharacterBinding {
            id: character(stored),
            name: name.to_owned(),
        }
    }

    #[test]
    fn insert_session_as_stores_the_given_name() {
        let mut db = setup_db();

        db.insert_session_as("sess", &blank_session(), "Ada Lovelace")
            .unwrap();

        assert_eq!(db.list_sessions().unwrap()[0].name, "Ada Lovelace");
    }

    #[test]
    fn setting_a_character_binds_it_and_leaves_the_messages_alone() {
        let mut db = setup_db();
        db.insert_session("sess", &make_session_with_messages())
            .unwrap();

        db.set_session_character("sess", Some(&binding("ada", "Ada")))
            .unwrap();

        let loaded = db.load_session("sess").unwrap();
        assert_eq!(loaded.character.as_ref(), Some(&character("ada")));
        assert_eq!(loaded.characters.len(), 1);
        assert_eq!(loaded.characters[0].id, character("ada"));
        assert_eq!(loaded.tree.node_count(), 2);
        assert_eq!(loaded.tree.node(1).unwrap().message.content, "Hi there!");
        assert_eq!(db.list_sessions().unwrap()[0].name, "Ada");
    }

    #[test]
    fn changing_the_character_replaces_the_attachment() {
        let mut db = setup_db();
        db.insert_session("sess", &blank_session()).unwrap();
        db.set_session_character("sess", Some(&binding("ada", "Ada")))
            .unwrap();

        db.set_session_character("sess", Some(&binding("bob", "Bob")))
            .unwrap();

        let loaded = db.load_session("sess").unwrap();
        let ids: Vec<&CharacterId> = loaded.characters.iter().map(|c| &c.id).collect();
        assert_eq!(ids, [&character("bob")]);
        assert_eq!(loaded.character.as_ref(), Some(&character("bob")));
    }

    #[test]
    fn clearing_the_character_restores_a_blank_session() {
        let mut db = setup_db();
        db.insert_session("sess", &blank_session()).unwrap();
        db.set_session_character("sess", Some(&binding("ada", "Ada")))
            .unwrap();

        db.set_session_character("sess", None).unwrap();

        let loaded = db.load_session("sess").unwrap();
        assert_eq!(loaded.character, None);
        assert!(loaded.characters.is_empty());
        assert_eq!(db.list_sessions().unwrap()[0].name, "Assistant");
    }

    #[test]
    fn a_custom_name_survives_a_character_change() {
        let mut db = setup_db();
        db.insert_session("sess", &blank_session()).unwrap();
        db.rename_session("sess", "Planning").unwrap();

        db.set_session_character("sess", Some(&binding("ada", "Ada")))
            .unwrap();

        assert_eq!(db.list_sessions().unwrap()[0].name, "Planning");
    }

    #[test]
    fn setting_a_character_reports_a_missing_session() {
        let mut db = setup_db();

        let error = db
            .set_session_character("nope", Some(&binding("ada", "Ada")))
            .unwrap_err();

        assert!(matches!(error, DbError::SessionNotFound { id } if id == "nope"));
    }

    #[test]
    fn delete_session_cascades() {
        let mut db = setup_db();
        let session = make_session_with_messages();
        db.insert_session("to-delete", &session).unwrap();

        db.delete_session("to-delete").unwrap();

        assert!(db.load_session("to-delete").is_err());

        let msg_count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
                params!["to-delete"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(msg_count, 0);

        let wb_count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM session_worldbooks WHERE session_id = ?1",
                params!["to-delete"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(wb_count, 0);
    }

    #[test]
    fn save_session_preserves_file_summaries() {
        let mut db = setup_db();
        let session = make_session_with_messages();
        db.insert_session("sess-fs", &session).unwrap();

        db.conn()
            .execute(
                "INSERT INTO file_summaries
             (session_id, content_hash, basename, summary, status, created_at, updated_at)
             VALUES ('sess-fs', 'hash-a', 'a.md', '', 'pending', 'now', 'now')",
                [],
            )
            .unwrap();

        db.save_session("sess-fs", &session).unwrap();

        let count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM file_summaries
                 WHERE session_id = 'sess-fs' AND content_hash = 'hash-a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "autosave must not cascade-delete file_summaries");
    }

    #[test]
    fn save_and_load_group_session_round_trips_attachments_and_settings() {
        use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
        use adamantine_core::session::{MessageTree, Session};

        let mut db = setup_db();

        let session = Session {
            tree: MessageTree::new(),
            model: None,
            character: None,
            characters: vec![
                CharacterAttachment {
                    id: character("alice"),
                    talkativeness: 0.7,
                    action_points: 0.3,
                },
                CharacterAttachment {
                    id: character("bob"),
                    talkativeness: 0.4,
                    action_points: 0.0,
                },
                CharacterAttachment {
                    id: character("charlie"),
                    talkativeness: 0.6,
                    action_points: 0.9,
                },
            ],
            chat_mode: ChatMode::WeightedRandom,
            scenario: None,
            worldbooks: vec![],
            persona: None,
            author_note: None,
        };

        db.insert_session("g1", &session).unwrap();
        let loaded = db.load_session("g1").unwrap();

        assert_eq!(loaded.characters.len(), 3);
        assert_eq!(loaded.characters[0].id, character("alice"));
        assert!((loaded.characters[0].talkativeness - 0.7).abs() < 1e-6);
        assert!((loaded.characters[0].action_points - 0.3).abs() < 1e-6);
        assert_eq!(loaded.characters[2].id, character("charlie"));
        assert!((loaded.characters[2].action_points - 0.9).abs() < 1e-6);
        assert!(matches!(loaded.chat_mode, ChatMode::WeightedRandom));
    }

    #[test]
    fn save_solo_session_mirrors_character_column() {
        use adamantine_core::group_chat::CharacterAttachment;
        use adamantine_core::session::{MessageTree, Session};

        let mut db = setup_db();

        let session = Session {
            tree: MessageTree::new(),
            characters: vec![CharacterAttachment::new(character("alice"))],
            ..Default::default()
        };
        db.insert_session("s1", &session).unwrap();

        let mirror: Option<String> = db
            .conn()
            .query_row(
                "SELECT character_id FROM sessions WHERE id = 's1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(mirror, Some(character("alice").to_string()));

        let loaded = db.load_session("s1").unwrap();
        assert_eq!(loaded.characters.len(), 1);
        assert_eq!(loaded.characters[0].id, character("alice"));
    }

    #[test]
    fn save_group_session_clears_character_mirror() {
        use adamantine_core::group_chat::CharacterAttachment;
        use adamantine_core::session::{MessageTree, Session};

        let mut db = setup_db();

        let session = Session {
            tree: MessageTree::new(),
            characters: vec![
                CharacterAttachment::new(character("alice")),
                CharacterAttachment::new(character("bob")),
            ],
            ..Default::default()
        };
        db.insert_session("g2", &session).unwrap();

        let mirror: Option<String> = db
            .conn()
            .query_row(
                "SELECT character_id FROM sessions WHERE id = 'g2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            mirror.is_none(),
            "character column should be NULL for group sessions"
        );
    }

    #[test]
    fn save_session_replaces_attachment_set_on_re_save() {
        use adamantine_core::group_chat::CharacterAttachment;
        use adamantine_core::session::{MessageTree, Session};

        let mut db = setup_db();

        let mut session = Session {
            tree: MessageTree::new(),
            characters: vec![
                CharacterAttachment::new(character("alice")),
                CharacterAttachment::new(character("bob")),
            ],
            ..Default::default()
        };
        db.insert_session("g3", &session).unwrap();

        session.characters = vec![CharacterAttachment::new(character("alice"))];
        db.save_session("g3", &session).unwrap();

        let count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM session_characters WHERE session_id = 'g3'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);

        let loaded = db.load_session("g3").unwrap();
        assert_eq!(loaded.characters.len(), 1);
        assert_eq!(loaded.characters[0].id, character("alice"));
    }

    #[test]
    fn load_session_synthesizes_attachment_from_legacy_character_column() {
        let db = setup_db();
        db.conn()
            .execute(
                "INSERT INTO sessions (id, character_id, created_at, updated_at)
             VALUES ('legacy', ?1, 'now', 'now')",
                [character("alice").to_string()],
            )
            .unwrap();
        db.conn()
            .execute(
                "DELETE FROM session_characters WHERE session_id = 'legacy'",
                [],
            )
            .unwrap();

        let loaded = db.load_session("legacy").unwrap();
        assert_eq!(loaded.characters.len(), 1);
        assert_eq!(loaded.characters[0].id, character("alice"));
        assert!((loaded.characters[0].talkativeness - 1.0).abs() < 1e-6);
    }

    #[test]
    fn save_and_load_message_round_trips_speaker_and_action_points() {
        let mut db = setup_db();

        let mut tree = MessageTree::new();
        let user_msg = Message::new(Role::User, "hello".to_owned());
        let user_id = tree.push(None, user_msg);

        let mut alice_msg = Message::new(Role::Assistant, "Alice: hi".to_owned());
        alice_msg.speaker = Some(character("alice"));
        alice_msg.pre_turn_action_points = Some(r#"{"alice":0.2,"bob":0.5}"#.to_owned());
        tree.push(Some(user_id), alice_msg);

        let session = Session {
            tree,
            ..Default::default()
        };
        db.insert_session("m1", &session).unwrap();

        let loaded = db.load_session("m1").unwrap();
        let nodes = loaded.tree.nodes();
        let assistant = nodes
            .iter()
            .find(|n| matches!(n.message.role, Role::Assistant))
            .unwrap();
        assert_eq!(
            assistant.message.speaker.as_ref(),
            Some(&character("alice"))
        );
        assert_eq!(
            assistant.message.pre_turn_action_points.as_deref(),
            Some(r#"{"alice":0.2,"bob":0.5}"#)
        );

        let user = nodes
            .iter()
            .find(|n| matches!(n.message.role, Role::User))
            .unwrap();
        assert!(user.message.speaker.is_none());
        assert!(user.message.pre_turn_action_points.is_none());
    }

    #[test]
    fn upsert_message_and_update_head() {
        let mut db = setup_db();
        let session = make_session_with_messages();
        db.insert_session("sess-upsert", &session).unwrap();

        let new_node = Node {
            id: 2,
            parent: Some(1),
            children: vec![],
            message: Message {
                role: Role::User,
                content: "Another message".to_owned(),
                timestamp: "2026-01-01T00:00:05Z".to_owned(),
                thought_seconds: None,
                speaker: None,
                pre_turn_action_points: None,
            },
        };

        db.upsert_message("sess-upsert", &new_node).unwrap();
        db.update_head("sess-upsert", Some(2)).unwrap();

        let loaded = db.load_session("sess-upsert").unwrap();
        assert_eq!(loaded.tree.head(), Some(2));
        assert_eq!(loaded.tree.node_count(), 3);

        let added = loaded.tree.node(2).unwrap();
        assert_eq!(added.message.content, "Another message");
        assert_eq!(added.parent, Some(1));
    }

    fn summary_message() -> Message {
        Message::new(Role::Summary, "They said hello.".to_owned())
    }

    #[test]
    fn splicing_moves_every_branch_under_the_new_message_and_keeps_the_one_shown() {
        let mut db = setup_db();
        branching_session(&mut db);
        db.select_branch("sess-branch", &[(0, 1)], 1).unwrap();

        db.splice_message("sess-branch", 3, 0, &summary_message())
            .unwrap();

        let mut tree = db.load_session("sess-branch").unwrap().tree;
        assert_eq!(tree.head(), Some(1));
        assert_eq!(tree.current_branch_ids(), [0, 3, 1]);
        assert_eq!(tree.node(0).unwrap().children, [3]);
        assert_eq!(tree.node(3).unwrap().children, [1, 2]);
        assert_eq!(tree.node(3).unwrap().message.content, "They said hello.");
        tree.switch_to(0);
        assert_eq!(
            tree.head(),
            Some(1),
            "the branch followed is still followed"
        );
    }

    #[test]
    fn loading_a_session_not_stored_says_so() {
        let loaded = setup_db().load_session("nope");

        assert!(
            matches!(&loaded, Err(DbError::SessionNotFound { id }) if id == "nope"),
            "{:?}",
            loaded.err()
        );
    }

    #[test]
    fn splicing_under_a_message_not_stored_names_it_and_stores_nothing() {
        let mut db = setup_db();
        db.insert_session("sess-splice", &make_session_with_messages())
            .unwrap();

        let error = db
            .splice_message("sess-splice", 2, 7, &summary_message())
            .unwrap_err();

        assert!(
            matches!(
                &error,
                DbError::MessageNotFound { session_id, node_id: 7 } if session_id == "sess-splice"
            ),
            "{error:?}"
        );
        let loaded = db.load_session("sess-splice").unwrap();
        assert_eq!(loaded.tree.node_count(), 2);
        assert_eq!(loaded.tree.node(0).unwrap().children, vec![1]);
    }

    #[test]
    fn splicing_under_an_id_already_taken_fails_and_leaves_the_session_as_it_was() {
        let mut db = setup_db();
        db.insert_session("sess-splice", &make_session_with_messages())
            .unwrap();

        let error = db
            .splice_message("sess-splice", 1, 0, &summary_message())
            .unwrap_err();

        assert!(matches!(error, DbError::Query { .. }), "{error:?}");
        let loaded = db.load_session("sess-splice").unwrap();
        assert_eq!(loaded.tree.node_count(), 2);
        let reply = loaded.tree.node(1).unwrap();
        assert_eq!(
            (reply.parent, reply.message.content.as_str()),
            (Some(0), "Hi there!")
        );
        assert_eq!(loaded.tree.node(0).unwrap().children, vec![1]);
    }

    #[test]
    fn upserting_a_message_keeps_the_branch_it_follows() {
        let mut db = setup_db();
        db.insert_session("sess-upsert", &make_session_with_messages())
            .unwrap();
        db.append_node("sess-upsert", &reply_node(0)).unwrap();
        db.select_branch("sess-upsert", &[(0, 1)], 1).unwrap();
        let mut edited = db
            .load_session("sess-upsert")
            .unwrap()
            .tree
            .node(0)
            .unwrap()
            .clone();
        edited.message.content = "Hello again".to_owned();

        db.upsert_message("sess-upsert", &edited).unwrap();

        let loaded = db.load_session("sess-upsert").unwrap();
        assert_eq!(loaded.tree.node(0).unwrap().message.content, "Hello again");
        assert_eq!(loaded.tree.preferred_child_map().get(&0), Some(&1));
    }

    #[test]
    fn session_author_note_round_trip_some() {
        let mut db = setup_db();
        let mut session = make_session_with_messages();
        session.author_note = Some(adamantine_core::author_note::AuthorNote {
            text: "Steer dramatic.".to_owned(),
            depth: 6,
            at_top: false,
        });

        db.insert_session("sess-an", &session).unwrap();
        let loaded = db.load_session("sess-an").unwrap();

        assert_eq!(loaded.author_note, session.author_note);
    }

    #[test]
    fn a_stored_note_keeps_its_depth_and_pin_without_text_and_blank_text_is_no_note() {
        let mut db = setup_db();
        let session = make_session_with_messages();
        db.insert_session("sess-note", &session).unwrap();
        let note = |text: &str, depth, at_top| AuthorNote {
            text: text.to_owned(),
            depth,
            at_top,
        };
        assert_eq!(
            db.session_author_note("sess-note").unwrap(),
            note("", DEFAULT_DEPTH, false)
        );

        db.set_session_author_note("sess-note", &note("Steer.", 7, true))
            .unwrap();
        assert_eq!(
            db.session_author_note("sess-note").unwrap(),
            note("Steer.", 7, true)
        );
        assert_eq!(
            db.load_session("sess-note").unwrap().author_note,
            Some(note("Steer.", 7, true))
        );

        db.set_session_author_note("sess-note", &note(" \n\t", 999, false))
            .unwrap();
        assert_eq!(
            db.session_author_note("sess-note").unwrap(),
            note("", 999, false)
        );
        assert_eq!(db.load_session("sess-note").unwrap().author_note, None);

        assert!(matches!(
            db.set_session_author_note("nope", &note("x", 1, false)),
            Err(DbError::SessionNotFound { .. })
        ));
        assert!(matches!(
            db.session_author_note("nope"),
            Err(DbError::SessionNotFound { .. })
        ));
    }

    #[test]
    fn a_note_depth_no_depth_can_have_reads_as_the_default_in_both_readers() {
        let mut db = setup_db();
        db.insert_session("sess-deep", &make_session_with_messages())
            .unwrap();
        db.conn().execute(
            "UPDATE sessions SET author_note = 'Steer.', author_note_depth = -1 WHERE id = 'sess-deep'",
            [],
        )
        .unwrap();

        assert_eq!(
            db.session_author_note("sess-deep").unwrap().depth,
            DEFAULT_DEPTH
        );
        assert_eq!(
            db.load_session("sess-deep")
                .unwrap()
                .author_note
                .map(|note| note.depth),
            Some(DEFAULT_DEPTH)
        );
    }

    #[test]
    fn session_author_note_save_round_trip_after_edit() {
        let mut db = setup_db();
        let mut session = make_session_with_messages();
        db.insert_session("sess-edit", &session).unwrap();

        session.author_note = Some(adamantine_core::author_note::AuthorNote {
            text: "later note".to_owned(),
            depth: 2,
            at_top: true,
        });
        db.save_session("sess-edit", &session).unwrap();

        let loaded = db.load_session("sess-edit").unwrap();
        assert_eq!(loaded.author_note, session.author_note);
    }

    #[test]
    fn upsert_message_replace_does_not_leave_stale_fts_terms() {
        let mut db = Database::in_memory();

        db.conn()
            .execute(
                "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s1', 'now', 'now')",
                [],
            )
            .unwrap();

        db.upsert_message(
            "s1",
            &adamantine_core::session::Node {
                id: 0,
                parent: None,
                children: vec![],
                message: adamantine_core::session::Message {
                    role: adamantine_core::session::Role::User,
                    content: "uniqueold".to_owned(),
                    timestamp: "now".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
        )
        .unwrap();

        let before: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'uniqueold'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(before, 1, "first upsert should index term");

        db.upsert_message(
            "s1",
            &adamantine_core::session::Node {
                id: 0,
                parent: None,
                children: vec![],
                message: adamantine_core::session::Message {
                    role: adamantine_core::session::Role::User,
                    content: "uniquenew".to_owned(),
                    timestamp: "now".to_owned(),
                    thought_seconds: None,
                    speaker: None,
                    pre_turn_action_points: None,
                },
            },
        )
        .unwrap();

        let stale: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'uniqueold'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stale, 0, "stale FTS term should be removed after replace");

        let fresh: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'uniquenew'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(fresh, 1, "new FTS term should be indexed after replace");
    }

    #[test]
    fn load_session_prefers_attachment_rows_over_legacy_character_column() {
        let db = setup_db();
        db.conn().execute(
            "INSERT INTO sessions (id, character_id, created_at, updated_at) VALUES ('gc', ?1, 'now', 'now')",
            [character("legacy").to_string()],
        )
        .unwrap();
        db.conn().execute(
            "INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness, action_points)
             VALUES ('gc', ?1, 0, 0.8, 0.2)",
            [character("bob").to_string()],
        )
        .unwrap();
        db.conn().execute(
            "INSERT INTO session_characters (session_id, character_id, attach_index, talkativeness, action_points)
             VALUES ('gc', ?1, 1, 0.5, 0.0)",
            [character("alice").to_string()],
        )
        .unwrap();

        let characters = db.load_session("gc").unwrap().characters;

        assert_eq!(characters.len(), 2);
        assert!(!characters.iter().any(|c| c.id == character("legacy")));
        assert_eq!(characters[0].id, character("bob"));
        assert_eq!(characters[1].id, character("alice"));
    }

    #[test]
    fn a_character_saved_under_its_own_name_leaves_its_sessions_names_alone() {
        use adamantine_core::group_chat::CharacterAttachment;

        let mut db = setup_db();
        let solo = Session {
            characters: vec![CharacterAttachment::new(character("alice"))],
            ..Session::default()
        };
        db.insert_session("solo", &solo).unwrap();
        db.conn()
            .execute("UPDATE sessions SET display_name = 'Listed before'", [])
            .unwrap();
        let mut card = db.load_character(&character("alice")).unwrap();
        card.description = "Changed.".to_owned();

        db.update_character(&character("alice"), &card).unwrap();

        let listed = db.list_sessions().unwrap();
        assert_eq!(listed[0].name, "Listed before");
    }

    #[test]
    fn renaming_a_character_renames_the_sessions_listed_under_its_name() {
        use adamantine_core::group_chat::CharacterAttachment;

        let mut db = setup_db();
        let cast = |names: &[&str]| Session {
            characters: names
                .iter()
                .map(|name| CharacterAttachment::new(character(name)))
                .collect(),
            ..Session::default()
        };
        db.insert_session("solo", &cast(&["alice"])).unwrap();
        db.insert_session("group", &cast(&["bob", "alice", "charlie"]))
            .unwrap();
        db.insert_session("named", &cast(&["alice"])).unwrap();
        db.rename_session("named", "Planning").unwrap();
        db.insert_session("other", &cast(&["bob"])).unwrap();
        let legacy = Session {
            character: Some(character("alice")),
            ..Session::default()
        };
        db.insert_session("legacy", &legacy).unwrap();
        db.conn()
            .execute(
                "UPDATE sessions SET updated_at = '2026-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        let mut card = db.load_character(&character("alice")).unwrap();
        card.name = "Alicia".to_owned();

        db.update_character(&character("alice"), &card).unwrap();

        let listed: HashMap<String, (String, String)> = db
            .list_sessions()
            .unwrap()
            .into_iter()
            .map(|entry| (entry.id, (entry.name, entry.updated_at)))
            .collect();
        let name = |id: &str| listed[id].0.as_str();
        assert_eq!(name("solo"), "Alicia");
        assert_eq!(name("group"), "bob, Alicia, charlie");
        assert_eq!(name("named"), "Planning");
        assert_eq!(name("other"), "bob");
        assert_eq!(name("legacy"), "Alicia");
        assert!(
            listed
                .values()
                .all(|(_, updated_at)| updated_at == "2026-01-01T00:00:00Z"),
            "{listed:?}"
        );
    }
}
