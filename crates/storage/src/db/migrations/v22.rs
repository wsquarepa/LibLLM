//! v22 keys Character cards and Personas by UUID (ADR-0018) and turns every reference to them
//! into a UUID foreign key: a session's character, cast and persona, each message's speaker, and
//! the keys of each message's pre-turn action-value snapshot.
//!
//! Each row's UUID is derived from its stored slug verbatim, so a restored backup from before
//! this migration migrates to the same UUIDs and the `config.toml` default persona still
//! resolves. The 3.x file-to-database tool keyed rows by raw file stem, so, as ADR-0018 records,
//! two rows of a kind can share a folded name and a name can be blank. A blank name becomes the
//! row's old slug, trimmed, and a name whose folded form an earlier row of its kind already has
//! gets the first free " (2)", " (3)" suffix; the renames are counted in one warning.
//!
//! A character reference names a card as 4.0 looked it up: the card stored under it as a slug,
//! else the first card by rowid whose stored name equals it exactly, else, as sessions `admc -c`
//! created hold, the card stored under its [`slugify`]d form. One that names no card becomes a
//! deleted character named after it, so the messages it spoke still read; a blank one names
//! nothing and is dropped. A deleted character leaves its group's cast unless no live member
//! would be left: a group left with one live member becomes a one-character session, and one
//! left with none keeps its deleted members. A group's own character column is a stale mirror and
//! is not resolved. A persona reference that names no persona is set to null. Each kind of loss
//! is counted in one warning.

use std::collections::{HashMap, HashSet};

use adamantine_core::character::{CHARACTER_KIND, slugify};
use adamantine_core::persona::PERSONA_KIND;
use adamantine_core::session::now_iso8601;
use adamantine_core::text::{first_free_name, folded_name};
use rusqlite::{Connection, params};
use uuid::Uuid;

use super::{migrated_id, query_error};
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 22;

/// A slug-keyed row: its slug and its name as stored.
struct KeyedRow {
    slug: String,
    name: String,
}

/// The name each of `rows` is stored under, in row order: its name trimmed, or its old slug
/// trimmed when that leaves nothing, with the first " (2)", " (3)" suffix whose folded form no
/// earlier row has when its own folded form is taken. Returns the names and how many were
/// suffixed.
fn distinct_names(rows: &[KeyedRow]) -> (Vec<String>, usize) {
    let mut taken = HashSet::new();
    let mut renamed = 0;
    let names = rows
        .iter()
        .map(|row| {
            let base = match row.name.trim() {
                "" => row.slug.trim(),
                trimmed => trimmed,
            };
            let name = first_free_name(
                base.to_owned(),
                |number| format!("{base} ({number})"),
                |name| taken.contains(&folded_name(name)),
            );
            taken.insert(folded_name(&name));
            if name != base {
                renamed += 1;
            }
            name
        })
        .collect();
    (names, renamed)
}

fn read_rows<T>(
    conn: &Connection,
    sql: &str,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let query = || {
        conn.prepare(sql)?
            .query_map([], read)?
            .collect::<rusqlite::Result<_>>()
    };
    query().map_err(|source| DbError::Query {
        context: format!("failed to read the slug-keyed rows: {sql}"),
        source,
    })
}

fn keyed_rows(conn: &Connection, table: &str) -> Result<Vec<KeyedRow>> {
    read_rows(
        conn,
        &format!("SELECT slug, name FROM {table} ORDER BY rowid"),
        |row| {
            Ok(KeyedRow {
                slug: row.get(0)?,
                name: row.get(1)?,
            })
        },
    )
}

/// Each stored card's UUID by its slug and by its name as stored before the migration renamed
/// it, the first card by rowid holding a name.
struct MigratedCards {
    by_slug: HashMap<String, Uuid>,
    by_stored_name: HashMap<String, Uuid>,
}

/// Rebuilds the characters table keyed by UUID, copying each row's content column for column.
/// Returns the cards' UUIDs and how many names were suffixed.
fn rekey_characters(conn: &Connection) -> Result<(MigratedCards, usize)> {
    let rows = keyed_rows(conn, "characters")?;
    let (names, renamed) = distinct_names(&rows);
    conn.execute_batch(
        "ALTER TABLE characters RENAME TO characters_by_slug;
         CREATE TABLE characters (
             id TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             name_key TEXT NOT NULL,
             description TEXT,
             personality TEXT,
             scenario TEXT,
             first_mes TEXT,
             mes_example TEXT,
             system_prompt TEXT,
             post_history_instructions TEXT,
             alternate_greetings TEXT,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             author_note TEXT,
             author_note_depth INTEGER NOT NULL DEFAULT 4,
             author_note_at_top INTEGER NOT NULL DEFAULT 0,
             creator_notes TEXT,
             picture_key TEXT,
             picture_png BLOB,
             deleted_at TEXT
         );
         CREATE UNIQUE INDEX idx_characters_name_key ON characters(name_key)
             WHERE deleted_at IS NULL;",
    )
    .map_err(query_error(
        "failed to rebuild the characters table keyed by UUID",
    ))?;
    let mut cards = MigratedCards {
        by_slug: HashMap::new(),
        by_stored_name: HashMap::new(),
    };
    for (row, name) in rows.iter().zip(&names) {
        let id = migrated_id(CHARACTER_KIND, &row.slug);
        conn.execute(
            "INSERT INTO characters (id, name, name_key, description, personality, scenario,
                 first_mes, mes_example, system_prompt, post_history_instructions,
                 alternate_greetings, created_at, updated_at, author_note, author_note_depth,
                 author_note_at_top, creator_notes, picture_key, picture_png)
             SELECT ?1, ?2, ?3, description, personality, scenario, first_mes, mes_example,
                 system_prompt, post_history_instructions, alternate_greetings, created_at,
                 updated_at, author_note, author_note_depth, author_note_at_top, creator_notes,
                 picture_key, picture_png
             FROM characters_by_slug WHERE slug = ?4",
            params![id.to_string(), name, folded_name(name), row.slug],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to key the character {:?} by UUID {id}", row.slug),
            source,
        })?;
        cards.by_slug.insert(row.slug.clone(), id);
        cards.by_stored_name.entry(row.name.clone()).or_insert(id);
    }
    conn.execute_batch("DROP TABLE characters_by_slug;")
        .map_err(query_error(
            "failed to drop the slug-keyed characters table",
        ))?;
    Ok((cards, renamed))
}

/// Rebuilds the personas table keyed by UUID. Returns each stored slug's UUID.
fn rekey_personas(conn: &Connection) -> Result<(HashMap<String, Uuid>, usize)> {
    let rows = keyed_rows(conn, "personas")?;
    let (names, renamed) = distinct_names(&rows);
    conn.execute_batch(
        "ALTER TABLE personas RENAME TO personas_by_slug;
         CREATE TABLE personas (
             id TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             name_key TEXT NOT NULL,
             persona TEXT NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             picture_key TEXT,
             picture_png BLOB
         );
         CREATE UNIQUE INDEX idx_personas_name_key ON personas(name_key);",
    )
    .map_err(query_error(
        "failed to rebuild the personas table keyed by UUID",
    ))?;
    let mut ids = HashMap::new();
    for (row, name) in rows.iter().zip(&names) {
        let id = migrated_id(PERSONA_KIND, &row.slug);
        conn.execute(
            "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at,
                 picture_key, picture_png)
             SELECT ?1, ?2, ?3, persona, created_at, updated_at, picture_key, picture_png
             FROM personas_by_slug WHERE slug = ?4",
            params![id.to_string(), name, folded_name(name), row.slug],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to key the persona {:?} by UUID {id}", row.slug),
            source,
        })?;
        ids.insert(row.slug.clone(), id);
    }
    conn.execute_batch("DROP TABLE personas_by_slug;")
        .map_err(query_error("failed to drop the slug-keyed personas table"))?;
    Ok((ids, renamed))
}

/// Resolves the stored character references to UUIDs, storing a deleted character for each one
/// that names no card.
struct CharacterReferences<'a> {
    conn: &'a Connection,
    cards: MigratedCards,
    /// The UUID of every deleted character stored so far.
    deleted: HashSet<Uuid>,
    now: String,
}

impl CharacterReferences<'_> {
    /// The UUID of the character `stored` names, or `None` for a blank reference. A reference
    /// that names no card is stored as a deleted character, once.
    fn resolve(&mut self, stored: &str) -> Result<Option<Uuid>> {
        if let Some(id) = self
            .cards
            .by_slug
            .get(stored)
            .or_else(|| self.cards.by_stored_name.get(stored))
            .or_else(|| self.cards.by_slug.get(&slugify(stored)))
        {
            return Ok(Some(*id));
        }
        let name = stored.trim();
        if name.is_empty() {
            return Ok(None);
        }
        let id = migrated_id(CHARACTER_KIND, stored);
        if self.deleted.insert(id) {
            self.conn
                .execute(
                    "INSERT INTO characters (id, name, name_key, description, personality,
                         scenario, first_mes, mes_example, system_prompt,
                         post_history_instructions, alternate_greetings, created_at, updated_at,
                         deleted_at)
                     VALUES (?1, ?2, ?3, '', '', '', '', '', '', '', '[]', ?4, ?4, ?4)",
                    params![id.to_string(), name, folded_name(name), self.now],
                )
                .map_err(|source| DbError::Query {
                    context: format!(
                        "failed to store the deleted character {id} for the reference {stored:?}"
                    ),
                    source,
                })?;
        }
        Ok(Some(id))
    }

    fn is_live(&self, id: Uuid) -> bool {
        !self.deleted.contains(&id)
    }
}

/// One stored cast member.
struct CastRow {
    session_id: String,
    stored: String,
    talkativeness: f64,
    action_points: f64,
}

/// One cast member after its reference is resolved.
#[derive(Clone, Copy)]
struct Member {
    id: Uuid,
    talkativeness: f64,
    action_points: f64,
}

/// A session's cast after its references are resolved, in attaching order.
struct Cast {
    members: Vec<Member>,
}

impl Cast {
    /// The cast with the deleted members of a group left out, unless no live member would be
    /// left. Returns the cast and how many members left it.
    fn without_deleted_members(self, references: &CharacterReferences<'_>) -> (Self, usize) {
        let live: Vec<_> = self
            .members
            .iter()
            .copied()
            .filter(|member| references.is_live(member.id))
            .collect();
        if self.members.len() < 2 || live.is_empty() {
            return (self, 0);
        }
        let left = self.members.len() - live.len();
        (Self { members: live }, left)
    }
}

/// The resolved casts of every session that has one, in attaching order, each member once.
fn resolved_casts(
    conn: &Connection,
    references: &mut CharacterReferences<'_>,
) -> Result<(Vec<(String, Cast)>, usize)> {
    let rows = read_rows(
        conn,
        "SELECT session_id, slug, talkativeness, action_points FROM session_characters
         ORDER BY session_id, attach_index, rowid",
        |row| {
            Ok(CastRow {
                session_id: row.get(0)?,
                stored: row.get(1)?,
                talkativeness: row.get(2)?,
                action_points: row.get(3)?,
            })
        },
    )?;
    let mut casts: Vec<(String, Cast)> = Vec::new();
    let mut dropped = 0;
    for row in rows {
        let Some(id) = references.resolve(&row.stored)? else {
            dropped += 1;
            continue;
        };
        if casts
            .last()
            .is_none_or(|(session, _)| *session != row.session_id)
        {
            casts.push((
                row.session_id.clone(),
                Cast {
                    members: Vec::new(),
                },
            ));
        }
        if let Some((_, cast)) = casts.last_mut() {
            if cast.members.iter().any(|member| member.id == id) {
                dropped += 1;
            } else {
                cast.members.push(Member {
                    id,
                    talkativeness: row.talkativeness,
                    action_points: row.action_points,
                });
            }
        }
    }
    Ok((casts, dropped))
}

/// Rebuilds the cast table on character UUIDs and stores `casts`, dropping the deleted members
/// of groups as [`Cast::without_deleted_members`] says. Returns the sessions whose cast leaves
/// them with one member, with that member, and how many members left a cast.
fn store_casts(
    conn: &Connection,
    casts: Vec<(String, Cast)>,
    references: &CharacterReferences<'_>,
) -> Result<(Vec<(String, Uuid)>, usize)> {
    conn.execute_batch(
        "DROP TABLE session_characters;
         CREATE TABLE session_characters (
             session_id     TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             character_id   TEXT NOT NULL REFERENCES characters(id),
             attach_index   INTEGER NOT NULL,
             talkativeness  REAL NOT NULL DEFAULT 0.5,
             action_points  REAL NOT NULL DEFAULT 0.0,
             PRIMARY KEY (session_id, character_id)
         );
         CREATE INDEX idx_session_characters_session
             ON session_characters(session_id, attach_index);
         CREATE INDEX idx_session_characters_character ON session_characters(character_id);",
    )
    .map_err(query_error(
        "failed to rebuild the session casts on character UUIDs",
    ))?;
    let mut solo = Vec::new();
    let mut left = 0;
    for (session_id, cast) in casts {
        let was_group = cast.members.len() > 1;
        let (cast, dropped) = cast.without_deleted_members(references);
        left += dropped;
        if let [only] = cast.members.as_slice()
            && was_group
        {
            solo.push((session_id.clone(), only.id));
        }
        for (
            index,
            Member {
                id,
                talkativeness,
                action_points,
            },
        ) in cast.members.into_iter().enumerate()
        {
            conn.execute(
                "INSERT INTO session_characters
                     (session_id, character_id, attach_index, talkativeness, action_points)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    session_id,
                    id.to_string(),
                    index as i64,
                    talkativeness,
                    action_points
                ],
            )
            .map_err(|source| DbError::Query {
                context: format!("failed to store character {id} in the cast of {session_id}"),
                source,
            })?;
        }
    }
    Ok((solo, left))
}

/// Links each session's character and persona by UUID, as a group left with one member links
/// that member, and drops the slug columns. A group's own character column is a stale mirror
/// and is ignored, so it links no character. Returns how many character and persona references
/// named nothing.
fn link_sessions(
    conn: &Connection,
    references: &mut CharacterReferences<'_>,
    personas: &HashMap<String, Uuid>,
    solo: &[(String, Uuid)],
) -> Result<(usize, usize)> {
    let sessions: Vec<(String, Option<String>, Option<String>)> = read_rows(
        conn,
        "SELECT id, character, persona FROM sessions ORDER BY rowid",
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    conn.execute_batch(
        "ALTER TABLE sessions ADD COLUMN character_id TEXT REFERENCES characters(id);
         ALTER TABLE sessions ADD COLUMN persona_id TEXT
             REFERENCES personas(id) ON DELETE SET NULL;",
    )
    .map_err(query_error(
        "failed to add the sessions' character and persona links",
    ))?;
    let groups: HashSet<String> = read_rows(
        conn,
        "SELECT session_id FROM session_characters GROUP BY session_id HAVING COUNT(*) > 1",
        |row| row.get(0),
    )?
    .into_iter()
    .collect();
    let solo: HashMap<&str, Uuid> = solo.iter().map(|(id, only)| (id.as_str(), *only)).collect();
    let (mut dropped_characters, mut dropped_personas) = (0, 0);
    for (session_id, character, persona) in sessions {
        let character = match (solo.get(session_id.as_str()), character) {
            (Some(only), _) => Some(*only),
            (None, _) if groups.contains(&session_id) => None,
            (None, Some(stored)) => {
                let id = references.resolve(&stored)?;
                dropped_characters += usize::from(id.is_none());
                id
            }
            (None, None) => None,
        };
        let persona = persona.and_then(|stored| {
            let id = personas.get(&stored).copied();
            dropped_personas += usize::from(id.is_none());
            id
        });
        conn.execute(
            "UPDATE sessions SET character_id = ?1, persona_id = ?2 WHERE id = ?3",
            params![
                character.map(|id| id.to_string()),
                persona.map(|id| id.to_string()),
                session_id
            ],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to link session {session_id} by UUID"),
            source,
        })?;
    }
    conn.execute_batch(
        "ALTER TABLE sessions DROP COLUMN character;
         ALTER TABLE sessions DROP COLUMN persona;",
    )
    .map_err(query_error("failed to drop the sessions' slug links"))?;
    Ok((dropped_characters, dropped_personas))
}

/// `snapshot`, a JSON object keyed by character references, keyed by their UUIDs instead. A key
/// that names nothing, and every key after the first that names the same character, is left
/// out. `None` when `snapshot` is not a JSON object.
fn rekeyed_snapshot(
    snapshot: &str,
    references: &mut CharacterReferences<'_>,
) -> Result<Option<String>> {
    let Ok(values) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(snapshot)
    else {
        return Ok(None);
    };
    let mut rekeyed = serde_json::Map::new();
    for (stored, value) in values {
        if let Some(id) = references.resolve(&stored)? {
            rekeyed.entry(id.to_string()).or_insert(value);
        }
    }
    Ok(Some(serde_json::Value::Object(rekeyed).to_string()))
}

/// Links each message's speaker by UUID, rekeys its pre-turn action-value snapshot and drops the
/// slug column. Returns how many speakers named nothing and how many snapshots could not be read
/// and were cleared.
fn link_messages(
    conn: &Connection,
    references: &mut CharacterReferences<'_>,
) -> Result<(usize, usize)> {
    type MessageRow = (String, i64, Option<String>, Option<String>);
    let messages: Vec<MessageRow> = read_rows(
        conn,
        "SELECT session_id, id, speaker_slug, pre_turn_action_points FROM messages
         WHERE speaker_slug IS NOT NULL OR pre_turn_action_points IS NOT NULL",
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    conn.execute_batch(
        "ALTER TABLE messages ADD COLUMN speaker_id TEXT REFERENCES characters(id);",
    )
    .map_err(query_error("failed to add the messages' speaker link"))?;
    let (mut dropped_speakers, mut cleared_snapshots) = (0, 0);
    for (session_id, message_id, speaker, snapshot) in messages {
        let speaker = match speaker {
            Some(stored) => {
                let id = references.resolve(&stored)?;
                dropped_speakers += usize::from(id.is_none());
                id
            }
            None => None,
        };
        let snapshot = match snapshot {
            Some(snapshot) => {
                let rekeyed = rekeyed_snapshot(&snapshot, references)?;
                cleared_snapshots += usize::from(rekeyed.is_none());
                rekeyed
            }
            None => None,
        };
        conn.execute(
            "UPDATE messages SET speaker_id = ?1, pre_turn_action_points = ?2
             WHERE session_id = ?3 AND id = ?4",
            params![
                speaker.map(|id| id.to_string()),
                snapshot,
                session_id,
                message_id
            ],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to link message {message_id} of session {session_id}"),
            source,
        })?;
    }
    conn.execute_batch("ALTER TABLE messages DROP COLUMN speaker_slug;")
        .map_err(query_error("failed to drop the messages' slug speaker"))?;
    Ok((dropped_speakers, cleared_snapshots))
}

/// What a session with characters is listed as until the user names it: its one character's
/// name, or its cast's names joined, the fourth and later counted.
fn listed_name(names: &[String]) -> String {
    match names {
        [first, second, third, rest @ ..] if !rest.is_empty() => {
            format!("{first}, {second}, {third}, +{} more", rest.len())
        }
        names => names.join(", "),
    }
}

/// Lists every session with characters under its characters' names, which 4.0 listed under
/// their slugs.
fn rename_listings(conn: &Connection) -> Result<()> {
    let sessions: Vec<(String, Option<String>)> = read_rows(
        conn,
        "SELECT s.id, c.name FROM sessions s LEFT JOIN characters c ON c.id = s.character_id
         WHERE s.character_id IS NOT NULL
            OR EXISTS (SELECT 1 FROM session_characters m WHERE m.session_id = s.id)",
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    for (session_id, solo) in sessions {
        let names = match solo {
            Some(name) => vec![name],
            None => read_cast_names(conn, &session_id)?,
        };
        conn.execute(
            "UPDATE sessions SET display_name = ?1 WHERE id = ?2",
            params![listed_name(&names), session_id],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to rename the listing of session {session_id}"),
            source,
        })?;
    }
    Ok(())
}

fn read_cast_names(conn: &Connection, session_id: &str) -> Result<Vec<String>> {
    let query = || {
        conn.prepare(
            "SELECT c.name FROM session_characters m JOIN characters c ON c.id = m.character_id
             WHERE m.session_id = ?1 ORDER BY m.attach_index",
        )?
        .query_map([session_id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()
    };
    query().map_err(|source| DbError::Query {
        context: format!("failed to read the cast names of session {session_id}"),
        source,
    })
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    let (cards, renamed_characters) = rekey_characters(conn)?;
    let (personas, renamed_personas) = rekey_personas(conn)?;
    if renamed_characters + renamed_personas > 0 {
        tracing::warn!(
            characters = renamed_characters,
            personas = renamed_personas,
            "character_migration.names_suffixed"
        );
    }
    let mut references = CharacterReferences {
        conn,
        cards,
        deleted: HashSet::new(),
        now: now_iso8601(),
    };
    let (casts, dropped_members) = resolved_casts(conn, &mut references)?;
    let (solo, left_casts) = store_casts(conn, casts, &references)?;
    let (dropped_characters, dropped_personas) =
        link_sessions(conn, &mut references, &personas, &solo)?;
    let (dropped_speakers, cleared_snapshots) = link_messages(conn, &mut references)?;
    rename_listings(conn)?;
    let deleted_characters = references.deleted.len();
    if deleted_characters
        + left_casts
        + dropped_members
        + dropped_characters
        + dropped_personas
        + dropped_speakers
        + cleared_snapshots
        > 0
    {
        tracing::warn!(
            deleted_characters,
            left_casts,
            duplicate_or_blank_members = dropped_members,
            blank_characters = dropped_characters,
            missing_personas = dropped_personas,
            blank_speakers = dropped_speakers,
            unreadable_snapshots = cleared_snapshots,
            "character_migration.references_repaired"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::db::migrations::run_migrations;
    use crate::db::migrations::tests::run_migrations_through;

    /// A database at v21 holding `sql`'s rows.
    fn v21_with(sql: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_through(&conn, VERSION - 1);
        conn.execute_batch(sql).unwrap();
        conn
    }

    fn character(slug: &str) -> String {
        migrated_id(CHARACTER_KIND, slug).to_string()
    }

    fn persona(slug: &str) -> String {
        migrated_id(PERSONA_KIND, slug).to_string()
    }

    fn texts(conn: &Connection, sql: &str) -> Vec<Option<String>> {
        let mut statement = conn.prepare(sql).unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn cast(conn: &Connection, session: &str) -> Vec<Option<String>> {
        texts(
            conn,
            &format!(
                "SELECT character_id FROM session_characters WHERE session_id = '{session}'
                 ORDER BY attach_index"
            ),
        )
    }

    fn session_link(conn: &Connection, session: &str, column: &str) -> Option<String> {
        conn.query_row(
            &format!("SELECT {column} FROM sessions WHERE id = ?1"),
            [session],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn rows_are_keyed_by_their_slugs_uuids_and_every_link_follows_them() {
        let conn = v21_with(
            "INSERT INTO characters (slug, name, created_at, updated_at) VALUES
                 ('ada-lovelace', 'Ada Lovelace', 'then', 'then'),
                 ('bob', 'Bob', 'then', 'then');
             INSERT INTO personas (slug, name, persona, created_at, updated_at) VALUES
                 ('charles', 'Charles', 'An inventor.', 'then', 'then');
             INSERT INTO sessions (id, character, persona, created_at, updated_at) VALUES
                 ('by-slug', 'ada-lovelace', 'charles', 'then', 'then'),
                 ('by-name', 'Bob', 'ghost', 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('by-slug', 'ada-lovelace', 0);
             INSERT INTO messages (id, session_id, role, content, timestamp, speaker_slug,
                 pre_turn_action_points)
             VALUES (0, 'by-slug', 'assistant', 'Hello', 'then', 'ada-lovelace',
                 '{\"ada-lovelace\": 1.5, \"Bob\": 0.5}');",
        );

        run_migrations(&conn).unwrap();

        assert_eq!(
            texts(&conn, "SELECT id FROM characters ORDER BY name"),
            [Some(character("ada-lovelace")), Some(character("bob"))]
        );
        assert_eq!(
            texts(&conn, "SELECT id FROM personas"),
            [Some(persona("charles"))]
        );
        assert_eq!(
            session_link(&conn, "by-slug", "character_id"),
            Some(character("ada-lovelace"))
        );
        assert_eq!(
            session_link(&conn, "by-slug", "persona_id"),
            Some(persona("charles"))
        );
        assert_eq!(
            session_link(&conn, "by-name", "character_id"),
            Some(character("bob")),
            "a name-valued reference finds the card under its slugified form"
        );
        assert_eq!(session_link(&conn, "by-name", "persona_id"), None);
        assert_eq!(cast(&conn, "by-slug"), [Some(character("ada-lovelace"))]);
        let (speaker, snapshot): (String, String) = conn
            .query_row(
                "SELECT speaker_id, pre_turn_action_points FROM messages",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(speaker, character("ada-lovelace"));
        let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
        assert_eq!(
            snapshot,
            serde_json::json!({ character("ada-lovelace"): 1.5, character("bob"): 0.5 })
        );
        assert_eq!(
            texts(&conn, "SELECT display_name FROM sessions ORDER BY id"),
            [Some("Bob".to_owned()), Some("Ada Lovelace".to_owned())]
        );
    }

    #[test]
    fn a_reference_holding_a_cards_exact_stored_name_links_that_card() {
        let conn = v21_with(
            "INSERT INTO characters (slug, name, created_at, updated_at) VALUES
                 ('Grace_Hopper', 'Grace Hopper', 'then', 'then'),
                 ('bob', 'Bob', 'then', 'then');
             INSERT INTO sessions (id, character, created_at, updated_at) VALUES
                 ('solo', 'Grace Hopper', 'then', 'then'),
                 ('group', NULL, 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('group', 'Grace Hopper', 0), ('group', 'bob', 1);
             INSERT INTO messages (id, session_id, role, content, timestamp, speaker_slug,
                 pre_turn_action_points)
             VALUES (0, 'group', 'assistant', 'Hello', 'then', 'Grace Hopper',
                 '{\"Grace Hopper\": 0.5}');",
        );

        run_migrations(&conn).unwrap();

        let grace = character("Grace_Hopper");
        assert_eq!(
            texts(
                &conn,
                "SELECT id FROM characters WHERE deleted_at IS NOT NULL"
            ),
            Vec::<Option<String>>::new(),
            "no reference 4.0 linked becomes a deleted character"
        );
        assert_eq!(
            session_link(&conn, "solo", "character_id"),
            Some(grace.clone())
        );
        assert_eq!(
            cast(&conn, "group"),
            [Some(grace.clone()), Some(character("bob"))]
        );
        assert_eq!(
            texts(&conn, "SELECT speaker_id FROM messages"),
            [Some(grace.clone())]
        );
        let snapshot: String = conn
            .query_row("SELECT pre_turn_action_points FROM messages", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&snapshot).unwrap(),
            serde_json::json!({ grace: 0.5 })
        );
    }

    #[test]
    fn a_reference_to_no_card_becomes_a_deleted_character_and_groups_keep_a_live_cast() {
        let conn = v21_with(
            "INSERT INTO characters (slug, name, created_at, updated_at) VALUES
                 ('ada', 'Ada', 'then', 'then'),
                 ('bob', 'Bob', 'then', 'then');
             INSERT INTO sessions (id, character, created_at, updated_at) VALUES
                 ('orphan', 'Gone Away', 'then', 'then'),
                 ('trio', NULL, 'then', 'then'),
                 ('pair', NULL, 'then', 'then'),
                 ('lost', NULL, 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('trio', 'ada', 0), ('trio', 'Gone Away', 1), ('trio', 'bob', 2),
                 ('pair', 'Gone Away', 0), ('pair', 'bob', 1),
                 ('lost', 'Gone Away', 0), ('lost', 'nobody', 1);
             INSERT INTO messages (id, session_id, role, content, timestamp, speaker_slug)
             VALUES (0, 'trio', 'assistant', 'Farewell', 'then', 'Gone Away');",
        );

        run_migrations(&conn).unwrap();

        let gone = character("Gone Away");
        let (name, deleted_at): (String, Option<String>) = conn
            .query_row(
                "SELECT name, deleted_at FROM characters WHERE id = ?1",
                [&gone],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(name, "Gone Away");
        assert!(deleted_at.is_some());
        assert_eq!(
            session_link(&conn, "orphan", "character_id"),
            Some(gone.clone())
        );
        assert_eq!(
            texts(&conn, "SELECT speaker_id FROM messages"),
            [Some(gone.clone())]
        );
        assert_eq!(
            cast(&conn, "trio"),
            [Some(character("ada")), Some(character("bob"))]
        );
        assert_eq!(cast(&conn, "pair"), [Some(character("bob"))]);
        assert_eq!(
            session_link(&conn, "pair", "character_id"),
            Some(character("bob")),
            "a group left with one live member becomes that member's chat"
        );
        assert_eq!(cast(&conn, "lost"), [Some(gone), Some(character("nobody"))]);
        assert_eq!(session_link(&conn, "lost", "character_id"), None);
    }

    #[test]
    fn a_groups_stale_legacy_character_is_ignored_and_mints_no_deleted_character() {
        let conn = v21_with(
            "INSERT INTO characters (slug, name, created_at, updated_at) VALUES
                 ('ada', 'Ada', 'then', 'then'),
                 ('bob', 'Bob', 'then', 'then');
             INSERT INTO sessions (id, character, created_at, updated_at) VALUES
                 ('group', 'Long Gone', 'then', 'then'),
                 ('lost', 'ada', 'then', 'then');
             INSERT INTO session_characters (session_id, slug, attach_index) VALUES
                 ('group', 'ada', 0), ('group', 'bob', 1),
                 ('lost', 'Gone Away', 0), ('lost', 'nobody', 1);",
        );

        run_migrations(&conn).unwrap();

        assert_eq!(
            texts(
                &conn,
                "SELECT name FROM characters WHERE deleted_at IS NOT NULL ORDER BY name"
            ),
            [Some("Gone Away".to_owned()), Some("nobody".to_owned())],
            "only the cast's own references become deleted characters"
        );
        assert_eq!(session_link(&conn, "group", "character_id"), None);
        assert_eq!(session_link(&conn, "lost", "character_id"), None);
        assert_eq!(
            texts(&conn, "SELECT display_name FROM sessions ORDER BY id"),
            [
                Some("Ada, Bob".to_owned()),
                Some("Gone Away, nobody".to_owned())
            ],
            "a group is listed under its cast"
        );
    }

    #[test]
    fn names_sharing_a_folded_form_are_suffixed_and_a_blank_name_takes_the_slug() {
        let conn = v21_with(
            "INSERT INTO characters (slug, name, created_at, updated_at) VALUES
                 ('ada', 'Ada', 'then', 'then'),
                 ('ADA', ' ada ', 'then', 'then'),
                 ('nameless', '  ', 'then', 'then');",
        );

        run_migrations(&conn).unwrap();

        let name = |slug: &str| -> String {
            conn.query_row(
                "SELECT name FROM characters WHERE id = ?1",
                [character(slug)],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(name("ada"), "Ada");
        assert_eq!(name("ADA"), "ada (2)");
        assert_eq!(name("nameless"), "nameless");
    }
}
