//! Character card rows keyed by UUID (ADR-0018).
//!
//! A name is stored trimmed and must not be empty. Names are unique case-insensitively among live
//! cards: the folded name is stored beside the name under a unique index that leaves out deleted
//! characters. A deleted character keeps its UUID and name so that the sessions and messages
//! naming it still read; it can be loaded by id but is never listed, found by name or changed.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, ffi, params};

use super::{Database, is_constraint, picture_key, read_uuid};
use crate::error::{DbError, Result};
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::session::now_iso8601;
use adamantine_core::text::folded_name;

/// Column tuple selected by `load_character`, in `SELECT` order.
type CharacterRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    i64,
    Option<String>,
);

fn author_note_columns(card: &CharacterCard) -> (Option<&str>, i64, i64) {
    match card.author_note.as_ref() {
        Some(note) => (
            Some(note.text.as_str()),
            note.depth as i64,
            note.at_top as i64,
        ),
        None => (None, adamantine_core::author_note::DEFAULT_DEPTH as i64, 0),
    }
}

/// The trimmed `name`. Errors with [`DbError::BlankCharacterName`] when nothing is left.
fn stored_name(name: &str) -> Result<&str> {
    match name.trim() {
        "" => Err(DbError::BlankCharacterName),
        trimmed => Ok(trimmed),
    }
}

fn alternate_greetings_json(card: &CharacterCard) -> Result<String> {
    serde_json::to_string(&card.alternate_greetings).map_err(|source| DbError::Json {
        context: "failed to serialize alternate_greetings".to_owned(),
        source: source.into(),
    })
}

/// The error for a write of a card named `name` that `source` refused: the live card already
/// holding the name when the refusal is the name index's, else a query error saying `operation`.
fn named_write_error(
    conn: &Connection,
    source: rusqlite::Error,
    id: &CharacterId,
    name: &str,
    operation: &str,
) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        match find_character(conn, name) {
            Ok(Some((_, holder))) => return DbError::CharacterNameInUse { name: holder },
            Ok(None) => {}
            Err(error) => return error,
        }
    }
    DbError::Query {
        context: format!("failed to {operation} character {id} named {name:?}"),
        source,
    }
}

fn require_live(changed: usize, id: &CharacterId) -> Result<()> {
    if changed == 0 {
        return Err(DbError::CharacterNotFound { id: id.clone() });
    }
    Ok(())
}

/// A stored character as a reference to it resolves: its name, and whether it is a deleted
/// character, which keeps the name and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCharacter {
    pub name: String,
    pub deleted: bool,
}

/// The character `id`, live or deleted, as a reference to it resolves. Errors with
/// [`DbError::CharacterNotFound`] when none is stored.
fn resolve_character(conn: &Connection, id: &CharacterId) -> Result<ResolvedCharacter> {
    conn.query_row(
        "SELECT name, deleted_at IS NOT NULL FROM characters WHERE id = ?1",
        [id.to_string()],
        |row| {
            Ok(ResolvedCharacter {
                name: row.get(0)?,
                deleted: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(|source| DbError::Query {
        context: format!("failed to resolve character {id}"),
        source,
    })?
    .ok_or_else(|| DbError::CharacterNotFound { id: id.clone() })
}

pub(super) fn load_character_name(conn: &Connection, id: &CharacterId) -> Result<String> {
    resolve_character(conn, id).map(|resolved| resolved.name)
}

fn find_character(conn: &Connection, name: &str) -> Result<Option<(CharacterId, String)>> {
    conn.query_row(
        "SELECT id, name FROM characters WHERE name_key = ?1 AND deleted_at IS NULL",
        [folded_name(name)],
        |row| Ok((CharacterId::from_uuid(read_uuid(row, 0)?), row.get(1)?)),
    )
    .optional()
    .map_err(|source| DbError::Query {
        context: format!("failed to look up the character named {name:?}"),
        source,
    })
}

/// Overwrites every field of the live card `id` but its picture, and, when the name changes,
/// gives the sessions listed under its old name the name it now has. It writes more than once, so
/// a caller that must change nothing on failure runs it inside a transaction, as
/// [`Database::replace_character`] does.
fn update_character(conn: &Connection, id: &CharacterId, card: &CharacterCard) -> Result<()> {
    let alternate_greetings_count = card.alternate_greetings.len();
    adamantine_core::timed_result!(
        tracing::Level::INFO,
        "db.character.update",
        id = tracing::field::display(id),
        alternate_greetings_count = alternate_greetings_count
        ; {
            let name = stored_name(&card.name)?;
            let alternate_greetings = alternate_greetings_json(card)?;
            let (note_text, note_depth, note_at_top) = author_note_columns(card);
            let renamed = load_character_name(conn, id)? != name;
            let changed = conn
                .execute(
                    "UPDATE characters SET name = ?1, name_key = ?2, description = ?3, personality = ?4, scenario = ?5, first_mes = ?6, mes_example = ?7, system_prompt = ?8, post_history_instructions = ?9, alternate_greetings = ?10, updated_at = ?11, author_note = ?12, author_note_depth = ?13, author_note_at_top = ?14, creator_notes = ?15
                     WHERE id = ?16 AND deleted_at IS NULL",
                    params![
                        name,
                        folded_name(name),
                        card.description,
                        card.personality,
                        card.scenario,
                        card.first_mes,
                        card.mes_example,
                        card.system_prompt,
                        card.post_history_instructions,
                        alternate_greetings,
                        now_iso8601(),
                        note_text,
                        note_depth,
                        note_at_top,
                        card.about(),
                        id.to_string(),
                    ],
                )
                .map_err(|source| named_write_error(conn, source, id, name, "update"))?;
            tracing::debug!(id = %id, changed, renamed, "db.character.update");
            require_live(changed, id)?;
            if renamed {
                super::sessions::rename_sessions_of_character(conn, id)?;
            }
            Ok(())
        }
    )
}

/// A write transaction for `operation` ("replacing", "updating") on the character `id`.
fn begin<'c>(
    conn: &'c mut Connection,
    id: &CharacterId,
    operation: &str,
) -> Result<Transaction<'c>> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|source| DbError::Query {
            context: format!("failed to begin {operation} character {id}"),
            source,
        })
}

fn commit(tx: Transaction<'_>, id: &CharacterId, operation: &str) -> Result<()> {
    tx.commit().map_err(|source| DbError::Query {
        context: format!("failed to commit {operation} character {id}"),
        source,
    })
}

impl Database {
    /// Stores `card` as a new card under a new UUIDv4 and returns its id. Errors with
    /// [`DbError::BlankCharacterName`] or [`DbError::CharacterNameInUse`] for a name a live card
    /// cannot take.
    pub fn insert_character(&self, card: &CharacterCard) -> Result<CharacterId> {
        self.insert_character_with_picture(card, None)
    }

    /// The character `id`, live or deleted, as a reference to it resolves: its name and whether
    /// it is a deleted character. Errors with [`DbError::CharacterNotFound`] when there is none.
    pub fn resolve_character(&self, id: &CharacterId) -> Result<ResolvedCharacter> {
        resolve_character(&self.conn, id)
    }

    /// The stored name of the character `id`, live or deleted, without reading its content.
    /// Errors with [`DbError::CharacterNotFound`] when there is none.
    pub fn load_character_name(&self, id: &CharacterId) -> Result<String> {
        load_character_name(&self.conn, id)
    }

    /// The live card whose name equals `name` case-insensitively, ignoring surrounding whitespace,
    /// with its stored name.
    pub fn find_character(&self, name: &str) -> Result<Option<(CharacterId, String)>> {
        find_character(&self.conn, name)
    }

    /// The picture of the character `id`, which must match `key` when there is one.
    fn character_picture(&self, id: &CharacterId, key: Option<&str>) -> Result<Option<Vec<u8>>> {
        match self.conn.query_row(
            "SELECT picture_png FROM characters WHERE id = ?1 AND (?2 IS NULL OR picture_key = ?2)",
            params![id.to_string(), key],
            |row| row.get(0),
        ) {
            Ok(png) => Ok(png),
            Err(rusqlite::Error::QueryReturnedNoRows) if key.is_some() => Ok(None),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                Err(DbError::CharacterNotFound { id: id.clone() })
            }
            Err(source) => Err(DbError::Query {
                context: format!("failed to load the picture of character {id}"),
                source,
            }),
        }
    }

    /// Loads a character's optional PNG bytes. Returns an error for an unknown id or read failure.
    pub fn load_character_picture(&self, id: &CharacterId) -> Result<Option<Vec<u8>>> {
        self.character_picture(id, None)
    }

    /// Loads PNG bytes only if the picture still matches the supplied content key.
    pub fn load_character_picture_for_key(
        &self,
        id: &CharacterId,
        key: &str,
    ) -> Result<Option<Vec<u8>>> {
        self.character_picture(id, Some(key))
    }

    /// Stores `card` and its optional PNG bytes as a new card under a new UUIDv4 and returns its id.
    ///
    /// Errors when the name is blank or a live card has it case-insensitively.
    pub fn insert_character_with_picture(
        &self,
        card: &CharacterCard,
        picture_png: Option<&[u8]>,
    ) -> Result<CharacterId> {
        let id = CharacterId::generate();
        let alternate_greetings_count = card.alternate_greetings.len();
        adamantine_core::timed_result!(
            tracing::Level::INFO,
            "db.character.insert",
            id = tracing::field::display(&id),
            alternate_greetings_count = alternate_greetings_count
            ; {
                let name = stored_name(&card.name)?;
                let now = now_iso8601();
                let alternate_greetings = alternate_greetings_json(card)?;
                let (note_text, note_depth, note_at_top) = author_note_columns(card);
                let picture_key = picture_png.map(picture_key);
                self.conn.execute(
                    "INSERT INTO characters (id, name, name_key, description, personality, scenario, first_mes, mes_example, system_prompt, post_history_instructions, alternate_greetings, created_at, updated_at, author_note, author_note_depth, author_note_at_top, creator_notes, picture_png, picture_key)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                    params![
                        id.to_string(),
                        name,
                        folded_name(name),
                        card.description,
                        card.personality,
                        card.scenario,
                        card.first_mes,
                        card.mes_example,
                        card.system_prompt,
                        card.post_history_instructions,
                        alternate_greetings,
                        now,
                        note_text,
                        note_depth,
                        note_at_top,
                        card.about(),
                        picture_png,
                        picture_key,
                    ],
                )
                .map_err(|source| named_write_error(&self.conn, source, &id, name, "insert"))?;
                Ok(id.clone())
            }
        )
    }

    /// The card `id`, live or deleted; a deleted character reads with its name and empty content.
    /// Errors with [`DbError::CharacterNotFound`] when there is none.
    pub fn load_character(&self, id: &CharacterId) -> Result<CharacterCard> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.character.load", id = tracing::field::display(id) ; {
            let (
                name,
                description,
                personality,
                scenario,
                first_mes,
                mes_example,
                system_prompt,
                post_history_instructions,
                alternate_greetings_json,
                author_note_text,
                author_note_depth,
                author_note_at_top,
                creator_notes,
            ): CharacterRow = self.conn.query_row(
                "SELECT name, description, personality, scenario, first_mes, mes_example,
                        system_prompt, post_history_instructions, alternate_greetings,
                        author_note, author_note_depth, author_note_at_top, creator_notes
                 FROM characters WHERE id = ?1",
                params![id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                        row.get(11)?,
                        row.get(12)?,
                    ))
                },
            )
            .map_err(|source| match source {
                rusqlite::Error::QueryReturnedNoRows => DbError::CharacterNotFound { id: id.clone() },
                source => DbError::Query {
                    context: format!("failed to load character {id}"),
                    source,
                },
            })?;

            let alternate_greetings: Vec<String> =
                serde_json::from_str(&alternate_greetings_json)
                    .map_err(|source| DbError::Json {
                        context: format!("failed to deserialize alternate_greetings of character {id}"),
                        source: source.into(),
                    })?;
            let depth = u32::try_from(author_note_depth).unwrap_or_else(|_| {
                tracing::warn!(
                    id = %id,
                    raw = author_note_depth,
                    default = adamantine_core::author_note::DEFAULT_DEPTH,
                    "db.character.load.author_note_depth_out_of_range"
                );
                adamantine_core::author_note::DEFAULT_DEPTH
            });
            let author_note = adamantine_core::author_note::AuthorNote::from_row_parts(
                author_note_text,
                depth,
                author_note_at_top != 0,
            );
            Ok(CharacterCard {
                name,
                description,
                creator_notes,
                personality,
                scenario,
                first_mes,
                mes_example,
                system_prompt,
                post_history_instructions,
                alternate_greetings,
                author_note,
            })
        })
    }

    /// Stores validated PNG bytes for a live card. Returns an error for an unknown or deleted
    /// card, or a write failure.
    pub fn set_character_picture(&self, id: &CharacterId, png: &[u8]) -> Result<()> {
        let changed = self
            .conn
            .execute(
                "UPDATE characters SET picture_png = ?1, updated_at = ?2, picture_key = ?3
                 WHERE id = ?4 AND deleted_at IS NULL",
                params![png, now_iso8601(), picture_key(png), id.to_string()],
            )
            .map_err(|source| DbError::Query {
                context: format!("failed to set the picture of character {id}"),
                source,
            })?;
        require_live(changed, id)
    }

    /// Every live card's id and name, ordered by name case-insensitively.
    pub fn list_characters(&self) -> Result<Vec<(CharacterId, String)>> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.character.list", ; {
            let query = || {
                self.conn.prepare(
                    "SELECT id, name FROM characters WHERE deleted_at IS NULL ORDER BY name_key, name",
                )?
                .query_map([], |row| {
                    Ok((CharacterId::from_uuid(read_uuid(row, 0)?), row.get(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            };
            let entries = query().map_err(|source| DbError::Query {
                context: "failed to list characters".to_owned(),
                source,
            })?;
            tracing::debug!(count = entries.len(), "db.character.list");
            Ok(entries)
        })
    }

    /// Returns the stored content key for a character's picture, if present.
    pub fn load_character_picture_key(&self, id: &CharacterId) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT picture_key FROM characters WHERE id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(|source| DbError::Query {
                context: format!("failed to load the picture key of character {id}"),
                source,
            })
    }

    /// Overwrites every field of the live card `id` but its picture, in place, so a changed name
    /// renames it and every reference to it holds. The sessions listed under the card's name are
    /// listed under the new one.
    ///
    /// Errors when the name is blank, another live card has it case-insensitively, or there is no
    /// live card `id`; nothing changes then.
    pub fn update_character(&mut self, id: &CharacterId, card: &CharacterCard) -> Result<()> {
        let tx = begin(&mut self.conn, id, "updating")?;
        update_character(&tx, id, card)?;
        commit(tx, id, "updating")
    }

    /// Overwrites every field of the live card `id`, its picture included, keeping its UUID.
    ///
    /// A `picture_png` of `None` clears the picture. Errors as [`Self::update_character`] does,
    /// and then changes nothing.
    pub fn replace_character(
        &mut self,
        id: &CharacterId,
        card: &CharacterCard,
        picture_png: Option<&[u8]>,
    ) -> Result<()> {
        let tx = begin(&mut self.conn, id, "replacing")?;
        update_character(&tx, id, card)?;
        tx.execute(
            "UPDATE characters SET picture_png = ?1, picture_key = ?2 WHERE id = ?3",
            params![picture_png, picture_png.map(picture_key), id.to_string()],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to replace the picture of character {id}"),
            source,
        })?;
        commit(tx, id, "replacing")
    }

    /// Makes the live card `id` a deleted character: its content and picture are cleared and its
    /// UUID and name kept, so its sessions and messages still name it, and the name is free. It
    /// leaves every group cast, and a group left with one member becomes that member's
    /// one-character session. Returns how many sessions linked it.
    ///
    /// Errors with [`DbError::CharacterNotFound`] when there is no live card `id`; nothing
    /// changes then.
    pub fn delete_character(&mut self, id: &CharacterId) -> Result<usize> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.character.delete", id = tracing::field::display(id) ; {
            let tx = begin(&mut self.conn, id, "deleting")?;
            let now = now_iso8601();
            let changed = tx
                .execute(
                    "UPDATE characters SET description = '', personality = '', scenario = '',
                         first_mes = '', mes_example = '', system_prompt = '',
                         post_history_instructions = '', alternate_greetings = '[]',
                         author_note = NULL, author_note_depth = ?1, author_note_at_top = 0,
                         creator_notes = NULL, picture_png = NULL, picture_key = NULL,
                         updated_at = ?2, deleted_at = ?2
                     WHERE id = ?3 AND deleted_at IS NULL",
                    params![
                        i64::from(adamantine_core::author_note::DEFAULT_DEPTH),
                        now,
                        id.to_string()
                    ],
                )
                .map_err(|source| DbError::Query {
                    context: format!("failed to delete character {id}"),
                    source,
                })?;
            require_live(changed, id)?;
            let sessions = super::sessions::release_deleted_character(&tx, id)?;
            commit(tx, id, "deleting")?;
            tracing::debug!(id = %id, sessions, "db.character.delete");
            Ok(sessions)
        })
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::character::CharacterCard;

    use super::*;

    fn named(name: &str) -> CharacterCard {
        CharacterCard {
            name: name.to_owned(),
            ..CharacterCard::default()
        }
    }

    #[test]
    fn loading_an_unknown_character_is_a_typed_not_found() {
        let db = Database::in_memory();
        let ghost = CharacterId::generate();

        let error = db.load_character(&ghost).unwrap_err();

        assert!(
            matches!(&error, DbError::CharacterNotFound { id } if *id == ghost),
            "{error:?}"
        );
    }

    fn make_card() -> CharacterCard {
        CharacterCard {
            name: "Aria".to_owned(),
            description: "A helpful AI companion.".to_owned(),
            creator_notes: None,
            personality: "Curious and kind.".to_owned(),
            scenario: "Fantasy world.".to_owned(),
            first_mes: "Hello, traveler!".to_owned(),
            mes_example: "Example dialogue here.".to_owned(),
            system_prompt: "You are Aria.".to_owned(),
            post_history_instructions: "Stay in character.".to_owned(),
            alternate_greetings: vec!["Greetings!".to_owned(), "Welcome!".to_owned()],
            author_note: None,
        }
    }

    #[test]
    fn renaming_onto_a_live_name_in_any_case_is_refused_and_names_the_holder() {
        let mut db = Database::in_memory();
        let aria = db
            .insert_character_with_picture(&make_card(), None)
            .unwrap();
        db.insert_character_with_picture(&named("Other Card"), None)
            .unwrap();

        let error = db
            .update_character(&aria, &named("  other CARD "))
            .unwrap_err();

        assert!(
            matches!(&error, DbError::CharacterNameInUse { name } if name == "Other Card"),
            "{error:?}"
        );
        assert_eq!(db.load_character(&aria).unwrap().name, "Aria");
        let error = db
            .insert_character_with_picture(&named("ARIA"), None)
            .unwrap_err();
        assert!(
            matches!(&error, DbError::CharacterNameInUse { name } if name == "Aria"),
            "{error:?}"
        );
        assert!(matches!(
            db.insert_character_with_picture(&named("   "), None),
            Err(DbError::BlankCharacterName)
        ));
    }

    #[test]
    fn character_round_trip() {
        let db = Database::in_memory();
        let card = make_card();

        let id = db.insert_character_with_picture(&card, None).unwrap();
        let loaded = db.load_character(&id).unwrap();

        assert_eq!(loaded.name, card.name);
        assert_eq!(loaded.description, card.description);
        assert_eq!(loaded.personality, card.personality);
        assert_eq!(loaded.scenario, card.scenario);
        assert_eq!(loaded.first_mes, card.first_mes);
        assert_eq!(loaded.mes_example, card.mes_example);
        assert_eq!(loaded.system_prompt, card.system_prompt);
        assert_eq!(
            loaded.post_history_instructions,
            card.post_history_instructions
        );
        assert_eq!(loaded.alternate_greetings, card.alternate_greetings);
        assert_eq!(loaded.author_note, card.author_note);
    }

    #[test]
    fn live_characters_are_listed_and_found_by_name_and_deleted_ones_are_not() {
        let mut db = Database::in_memory();
        let zara = db
            .insert_character_with_picture(&named("Zara"), None)
            .unwrap();
        let aria = db
            .insert_character_with_picture(&named(" aria "), None)
            .unwrap();
        let gone = db
            .insert_character_with_picture(&named("Gone"), None)
            .unwrap();
        db.conn()
            .execute(
                "UPDATE characters SET deleted_at = 'then' WHERE id = ?1",
                [gone.to_string()],
            )
            .unwrap();

        assert_eq!(
            db.list_characters().unwrap(),
            [(aria.clone(), "aria".to_owned()), (zara, "Zara".to_owned())]
        );
        assert_eq!(
            db.find_character("ARIA").unwrap(),
            Some((aria, "aria".to_owned()))
        );
        assert_eq!(db.find_character("gone").unwrap(), None);
        assert_eq!(db.load_character(&gone).unwrap().name, "Gone");
        assert!(matches!(
            db.update_character(&gone, &named("Back")),
            Err(DbError::CharacterNotFound { .. })
        ));
        db.insert_character_with_picture(&named("GONE"), None)
            .unwrap();
    }

    #[test]
    fn deleting_a_character_clears_its_content_and_picture_and_keeps_its_id_and_name() {
        let mut db = Database::in_memory();
        let mut card = make_card();
        card.author_note = Some(adamantine_core::author_note::AuthorNote {
            text: "Stay in scene.".to_owned(),
            depth: 2,
            at_top: true,
        });
        card.creator_notes = Some("About Aria.".to_owned());
        let aria = db
            .insert_character_with_picture(&card, Some(b"png"))
            .unwrap();

        assert_eq!(db.delete_character(&aria).unwrap(), 0);

        assert_eq!(
            format!("{:?}", db.load_character(&aria).unwrap()),
            format!("{:?}", named("Aria")),
            "only the name is left"
        );
        assert_eq!(db.load_character_picture_key(&aria).unwrap(), None);
        assert_eq!(db.load_character_picture(&aria).unwrap(), None);
        assert_eq!(
            db.resolve_character(&aria).unwrap(),
            ResolvedCharacter {
                name: "Aria".to_owned(),
                deleted: true
            }
        );
        assert!(db.list_characters().unwrap().is_empty());
        assert!(matches!(
            db.delete_character(&aria),
            Err(DbError::CharacterNotFound { id }) if id == aria
        ));
        let again = db
            .insert_character_with_picture(&named("aria"), None)
            .unwrap();
        assert_eq!(
            db.resolve_character(&again).unwrap(),
            ResolvedCharacter {
                name: "aria".to_owned(),
                deleted: false
            }
        );
    }

    #[test]
    fn updating_a_character_renames_it_in_place() {
        let mut db = Database::in_memory();
        let card = make_card();
        let id = db.insert_character_with_picture(&card, None).unwrap();

        let mut updated = card.clone();
        updated.name = "Aria Updated".to_owned();
        updated.alternate_greetings = vec!["New greeting".to_owned()];
        db.update_character(&id, &updated).unwrap();

        let loaded = db.load_character(&id).unwrap();
        assert_eq!(loaded.name, "Aria Updated");
        assert_eq!(loaded.alternate_greetings, vec!["New greeting".to_owned()]);
        assert_eq!(
            db.list_characters().unwrap(),
            [(id, "Aria Updated".to_owned())]
        );
    }

    #[test]
    fn character_author_note_round_trip_some() {
        let db = Database::in_memory();
        let mut card = make_card();
        card.author_note = Some(adamantine_core::author_note::AuthorNote {
            text: "Stay in scene.".to_owned(),
            depth: 3,
            at_top: false,
        });

        let id = db.insert_character_with_picture(&card, None).unwrap();
        let loaded = db.load_character(&id).unwrap();

        assert_eq!(loaded.author_note, card.author_note);
    }

    #[test]
    fn character_author_note_update_round_trip() {
        let mut db = Database::in_memory();
        let card = make_card();
        let id = db.insert_character_with_picture(&card, None).unwrap();

        let mut updated = card.clone();
        updated.author_note = Some(adamantine_core::author_note::AuthorNote {
            text: "edit later".to_owned(),
            depth: 1,
            at_top: true,
        });
        db.update_character(&id, &updated).unwrap();

        let loaded = db.load_character(&id).unwrap();
        assert_eq!(loaded.author_note, updated.author_note);
    }
}
