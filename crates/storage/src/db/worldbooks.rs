//! World book rows keyed by UUID, with their entries stored as JSON in list order.
//!
//! A name is stored trimmed and must not be empty. Names are unique case-insensitively: the
//! folded name (ADR-0018) is stored beside the name under a unique index.

use adamantine_core::session::now_iso8601;
use adamantine_core::text::folded_name;
use adamantine_core::worldinfo::{Entry, WorldBook};
use rusqlite::{OptionalExtension, ffi, params};
use uuid::Uuid;

use super::{Database, is_constraint, read_uuid};
use crate::error::{DbError, Result};

/// A stored World book's identity and name, as lists and lookups by name return it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldBookListing {
    pub id: Uuid,
    pub name: String,
}

/// The trimmed `name`. Errors with [`DbError::BlankWorldbookName`] when nothing is left.
fn stored_name(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(DbError::BlankWorldbookName);
    }
    Ok(trimmed)
}

fn entries_json(id: Uuid, entries: &[Entry]) -> Result<String> {
    serde_json::to_string(entries).map_err(|source| DbError::Json {
        context: format!("failed to encode the entries of world book {id}"),
        source: source.into(),
    })
}

fn named_write_error(source: rusqlite::Error, id: Uuid, name: &str, operation: &str) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        DbError::WorldbookNameInUse {
            name: name.to_owned(),
        }
    } else {
        DbError::Query {
            context: format!("failed to {operation} world book {id} named {name:?}"),
            source,
        }
    }
}

fn require_book(changed: usize, id: Uuid) -> Result<()> {
    if changed == 0 {
        return Err(DbError::WorldbookNotFound { id });
    }
    Ok(())
}

impl Database {
    /// Stores `book` as a new World book under a new UUIDv4 and returns the UUID.
    ///
    /// Errors when the name is blank or another book has it case-insensitively.
    pub fn insert_worldbook(&self, book: &WorldBook) -> Result<Uuid> {
        let id = Uuid::new_v4();
        let name = stored_name(&book.name)?;
        let entries = entries_json(id, &book.entries)?;
        let now = now_iso8601();
        self.conn
            .execute(
                "INSERT INTO worldbooks (id, name, name_key, entries, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id.to_string(), name, folded_name(name), entries, now],
            )
            .map_err(|source| named_write_error(source, id, name, "insert"))?;
        tracing::debug!(%id, entry_count = book.entries.len(), "db.worldbook.insert");
        Ok(id)
    }

    /// The World book `id`. Errors with [`DbError::WorldbookNotFound`] when there is none, and
    /// with [`DbError::Json`] when its entries cannot be read.
    pub fn get_worldbook(&self, id: Uuid) -> Result<WorldBook> {
        let (name, entries) = self
            .conn
            .query_row(
                "SELECT name, entries FROM worldbooks WHERE id = ?1",
                [id.to_string()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|source| DbError::Query {
                context: format!("failed to load world book {id}"),
                source,
            })?
            .ok_or(DbError::WorldbookNotFound { id })?;
        let entries = serde_json::from_str(&entries).map_err(|source| DbError::Json {
            context: format!("failed to decode the entries of world book {id}"),
            source: source.into(),
        })?;
        Ok(WorldBook { name, entries })
    }

    /// The World book whose name equals `name` case-insensitively, ignoring surrounding
    /// whitespace, if there is one.
    pub fn find_worldbook(&self, name: &str) -> Result<Option<WorldBookListing>> {
        self.conn
            .query_row(
                "SELECT id, name FROM worldbooks WHERE name_key = ?1",
                [folded_name(name)],
                |row| {
                    Ok(WorldBookListing {
                        id: read_uuid(row, 0)?,
                        name: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|source| DbError::Query {
                context: format!("failed to look up the world book named {name:?}"),
                source,
            })
    }

    /// Every World book, ordered by name case-insensitively.
    pub fn list_worldbooks(&self) -> Result<Vec<WorldBookListing>> {
        let query = || {
            self.conn
                .prepare("SELECT id, name FROM worldbooks ORDER BY name_key, name")?
                .query_map([], |row| {
                    Ok(WorldBookListing {
                        id: read_uuid(row, 0)?,
                        name: row.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()
        };
        query().map_err(|source| DbError::Query {
            context: "failed to list world books".to_owned(),
            source,
        })
    }

    /// Replaces the name and entries of the World book `id`, keeping its UUID and so every
    /// reference to it.
    ///
    /// Errors when the name is blank, another book has it case-insensitively, or there is no
    /// book `id`; nothing changes then.
    pub fn save_worldbook(&self, id: Uuid, book: &WorldBook) -> Result<()> {
        let name = stored_name(&book.name)?;
        let entries = entries_json(id, &book.entries)?;
        let changed = self
            .conn
            .execute(
                "UPDATE worldbooks SET name = ?1, name_key = ?2, entries = ?3, updated_at = ?4
                 WHERE id = ?5",
                params![
                    name,
                    folded_name(name),
                    entries,
                    now_iso8601(),
                    id.to_string()
                ],
            )
            .map_err(|source| named_write_error(source, id, name, "save"))?;
        tracing::debug!(%id, entry_count = book.entries.len(), changed, "db.worldbook.save");
        require_book(changed, id)
    }

    /// Renames the World book `id`, changing nothing else.
    ///
    /// Errors when the name is blank, another book has it case-insensitively, or there is no
    /// book `id`; nothing changes then.
    pub fn rename_worldbook(&self, id: Uuid, name: &str) -> Result<()> {
        let name = stored_name(name)?;
        let changed = self
            .conn
            .execute(
                "UPDATE worldbooks SET name = ?1, name_key = ?2, updated_at = ?3 WHERE id = ?4",
                params![name, folded_name(name), now_iso8601(), id.to_string()],
            )
            .map_err(|source| named_write_error(source, id, name, "rename"))?;
        require_book(changed, id)
    }

    /// Deletes the World book `id`; its session attachments go with it.
    ///
    /// Errors with [`DbError::WorldbookNotFound`] when there is no book `id`.
    pub fn delete_worldbook(&self, id: Uuid) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM worldbooks WHERE id = ?1", [id.to_string()])
            .map_err(|source| DbError::Query {
                context: format!("failed to delete world book {id}"),
                source,
            })?;
        tracing::debug!(%id, changed, "db.worldbook.delete");
        require_book(changed, id)
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::session::Session;
    use adamantine_core::worldinfo::{Entry, WorldBook};

    use super::*;

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        (dir, db)
    }

    fn book(name: &str) -> WorldBook {
        WorldBook {
            name: name.to_owned(),
            entries: vec![Entry {
                title: "Dragons".to_owned(),
                keys: vec!["dragon".to_owned()],
                secondary_keys: vec!["fire".to_owned()],
                selective: true,
                content: "Dragons breathe fire.".to_owned(),
                constant: false,
                enabled: true,
                order: 10,
                depth: 4,
                case_sensitive: false,
            }],
        }
    }

    #[test]
    fn a_new_book_is_stored_under_a_new_uuidv4_with_its_name_trimmed() {
        let (_dir, db) = database();

        let id = db.insert_worldbook(&book("  Test Lore ")).unwrap();

        assert_eq!(id.get_version_num(), 4);
        let stored = db.get_worldbook(id).unwrap();
        assert_eq!(stored.name, "Test Lore");
        assert_eq!(stored.entries, book("x").entries);
    }

    #[test]
    fn a_book_is_found_by_its_name_in_any_capitalisation() {
        let (_dir, db) = database();
        let id = db.insert_worldbook(&book("Middle Earth")).unwrap();

        let found = db.find_worldbook(" middle EARTH").unwrap();

        assert_eq!(
            found,
            Some(WorldBookListing {
                id,
                name: "Middle Earth".to_owned()
            })
        );
        assert_eq!(db.find_worldbook("Middle-Earth").unwrap(), None);
    }

    #[test]
    fn names_are_unique_case_insensitively_and_never_blank() {
        let (_dir, db) = database();
        let ada = db.insert_worldbook(&book("Ada")).unwrap();
        let bea = db.insert_worldbook(&book("Bea")).unwrap();

        let taken = |result: Result<_>| matches!(result, Err(DbError::WorldbookNameInUse { name }) if name == "ADA");
        assert!(taken(db.insert_worldbook(&book("ADA")).map(drop)));
        assert!(taken(db.save_worldbook(bea, &book("ADA"))));
        assert!(taken(db.rename_worldbook(bea, "ADA")));
        assert!(matches!(
            db.rename_worldbook(ada, "  "),
            Err(DbError::BlankWorldbookName)
        ));
        assert_eq!(db.get_worldbook(bea).unwrap().name, "Bea");
        assert_eq!(db.get_worldbook(ada).unwrap().name, "Ada");
    }

    #[test]
    fn saving_and_renaming_keep_the_uuid() {
        let (_dir, db) = database();
        let id = db.insert_worldbook(&book("Lore")).unwrap();

        db.save_worldbook(
            id,
            &WorldBook {
                name: "LORE".to_owned(),
                entries: Vec::new(),
            },
        )
        .unwrap();
        db.rename_worldbook(id, "Annals").unwrap();

        let stored = db.get_worldbook(id).unwrap();
        assert_eq!((stored.name.as_str(), stored.entries.len()), ("Annals", 0));
        assert_eq!(
            db.list_worldbooks().unwrap(),
            [WorldBookListing {
                id,
                name: "Annals".to_owned()
            }]
        );
    }

    #[test]
    fn books_are_listed_by_name_case_insensitively() {
        let (_dir, db) = database();
        let zeta = db.insert_worldbook(&book("zeta")).unwrap();
        let alpha = db.insert_worldbook(&book("Alpha")).unwrap();

        let ids: Vec<Uuid> = db
            .list_worldbooks()
            .unwrap()
            .into_iter()
            .map(|listing| listing.id)
            .collect();

        assert_eq!(ids, [alpha, zeta]);
    }

    #[test]
    fn deleting_a_book_detaches_it_from_every_session() {
        let (_dir, mut db) = database();
        let gone = db.insert_worldbook(&book("Gone")).unwrap();
        let kept = db.insert_worldbook(&book("Kept")).unwrap();
        let session = Session {
            worldbooks: vec![gone, kept],
            ..Session::default()
        };
        db.insert_session("s", &session).unwrap();

        db.delete_worldbook(gone).unwrap();

        assert_eq!(db.load_session("s").unwrap().worldbooks, [kept]);
        assert!(matches!(
            db.get_worldbook(gone),
            Err(DbError::WorldbookNotFound { id }) if id == gone
        ));
        assert!(matches!(
            db.delete_worldbook(gone),
            Err(DbError::WorldbookNotFound { .. })
        ));
    }
}
