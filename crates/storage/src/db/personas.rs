//! Persona profile CRUD operations against the SQLite personas table.

use rusqlite::{Connection, OptionalExtension, params};

use super::picture_key;
use crate::error::{DbError, Result};
use adamantine_core::persona::PersonaFile;
use adamantine_core::session::now_iso8601;

pub fn insert_persona(conn: &Connection, slug: &str, persona: &PersonaFile) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.insert", slug = slug ; {
        let now = now_iso8601();
        conn.execute(
            "INSERT INTO personas (slug, name, persona, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![slug, persona.name, persona.persona, now, now],
        )
        .map_err(|source| DbError::Query {
            context: "failed to insert persona".to_owned(),
            source,
        })?;
        Ok(())
    })
}

pub fn load_persona(conn: &Connection, slug: &str) -> Result<PersonaFile> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.load", slug = slug ; {
        conn.query_row(
            "SELECT name, persona FROM personas WHERE slug = ?1",
            params![slug],
            |row| {
                let name: String = row.get(0)?;
                let persona: String = row.get(1)?;
                Ok(PersonaFile { name, persona })
            },
        )
        .map_err(|source| match source {
            rusqlite::Error::QueryReturnedNoRows => DbError::PersonaNotFound {
                slug: slug.to_owned(),
            },
            source => DbError::Query {
                context: format!("failed to load persona: {slug}"),
                source,
            },
        })
    })
}

pub fn load_picture_key(conn: &Connection, slug: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT picture_key FROM personas WHERE slug = ?1",
        [slug],
        |row| row.get(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(|source| DbError::Query {
        context: format!("failed to load persona picture key: {slug}"),
        source,
    })
}

pub fn load_picture(conn: &Connection, slug: &str, key: Option<&str>) -> Result<Option<Vec<u8>>> {
    match conn.query_row(
        "SELECT picture_png FROM personas WHERE slug = ?1 AND (?2 IS NULL OR picture_key = ?2)",
        params![slug, key],
        |row| row.get(0),
    ) {
        Ok(png) => Ok(png),
        Err(rusqlite::Error::QueryReturnedNoRows) if key.is_some() => Ok(None),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(DbError::PersonaNotFound {
            slug: slug.to_owned(),
        }),
        Err(source) => Err(DbError::Query {
            context: format!("failed to load persona picture: {slug}"),
            source,
        }),
    }
}

pub fn set_picture(conn: &Connection, slug: &str, png: &[u8]) -> Result<()> {
    let affected = conn
        .execute(
            "UPDATE personas SET picture_png = ?1, updated_at = ?2, picture_key = ?3 WHERE slug = ?4",
            params![png, now_iso8601(), picture_key(png), slug],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to set persona picture: {slug}"),
            source,
        })?;
    if affected == 0 {
        return Err(DbError::PersonaNotFound {
            slug: slug.to_owned(),
        });
    }
    Ok(())
}

pub fn list_personas(conn: &Connection) -> Result<Vec<(String, String)>> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.list", ; {
        let entries = super::query_slug_name_pairs(
            conn,
            "SELECT slug, name FROM personas ORDER BY name",
            "failed to list personas",
        )?;
        tracing::debug!(count = entries.len(), "db.persona.list");
        Ok(entries)
    })
}

pub fn update_persona(conn: &Connection, slug: &str, persona: &PersonaFile) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.update", slug = slug ; {
        let now = now_iso8601();
        let affected = conn
            .execute(
                "UPDATE personas SET name = ?1, persona = ?2, updated_at = ?3 WHERE slug = ?4",
                params![persona.name, persona.persona, now, slug],
            )
            .map_err(|source| DbError::Query {
                context: "failed to update persona".to_owned(),
                source,
            })?;
        tracing::debug!(slug = slug, affected = affected, "db.persona.update");
        if affected == 0 {
            return Err(DbError::PersonaNotFound { slug: slug.to_owned() });
        }
        Ok(())
    })
}

/// Overwrites every field of the persona at `slug`, keeping its slug. A persona file carries no
/// picture, so the stored picture is cleared.
///
/// Returns an error for an unknown slug or a database failure, and then changes nothing.
pub fn replace_persona(conn: &Connection, slug: &str, persona: &PersonaFile) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.replace", slug = slug ; {
        let affected = conn
            .execute(
                "UPDATE personas SET name = ?1, persona = ?2, picture_png = NULL,
                     picture_key = NULL, updated_at = ?3
                 WHERE slug = ?4",
                params![persona.name, persona.persona, now_iso8601(), slug],
            )
            .map_err(|source| DbError::Query {
                context: "failed to replace persona".to_owned(),
                source,
            })?;
        if affected == 0 {
            return Err(DbError::PersonaNotFound { slug: slug.to_owned() });
        }
        Ok(())
    })
}

pub fn delete_persona(conn: &Connection, slug: &str) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.persona.delete", slug = slug ; {
        let affected = conn
            .execute("DELETE FROM personas WHERE slug = ?1", params![slug])
            .map_err(|source| DbError::Query {
                context: "failed to delete persona".to_owned(),
                source,
            })?;
        tracing::debug!(slug = slug, affected = affected, "db.persona.delete");
        if affected == 0 {
            return Err(DbError::PersonaNotFound { slug: slug.to_owned() });
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::db::migrations::run_migrations;
    use adamantine_core::persona::PersonaFile;

    use super::*;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();
        conn
    }

    #[test]
    fn loading_an_unknown_persona_is_a_typed_not_found() {
        let conn = setup_db();

        let error = load_persona(&conn, "ghost").unwrap_err();

        assert!(
            matches!(&error, DbError::PersonaNotFound { slug } if slug == "ghost"),
            "{error:?}"
        );
    }

    #[test]
    fn persona_round_trip() {
        let conn = setup_db();
        let persona = PersonaFile {
            name: "Alice".to_owned(),
            persona: "A curious explorer.".to_owned(),
        };

        insert_persona(&conn, "alice", &persona).unwrap();
        let loaded = load_persona(&conn, "alice").unwrap();

        assert_eq!(loaded.name, persona.name);
        assert_eq!(loaded.persona, persona.persona);
    }

    #[test]
    fn list_personas_ordering() {
        let conn = setup_db();

        let persona_z = PersonaFile {
            name: "Zara".to_owned(),
            persona: "A wise sage.".to_owned(),
        };
        let persona_a = PersonaFile {
            name: "Alice".to_owned(),
            persona: "A curious explorer.".to_owned(),
        };

        insert_persona(&conn, "zara", &persona_z).unwrap();
        insert_persona(&conn, "alice", &persona_a).unwrap();

        let list = list_personas(&conn).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], ("alice".to_owned(), "Alice".to_owned()));
        assert_eq!(list[1], ("zara".to_owned(), "Zara".to_owned()));
    }

    #[test]
    fn a_picture_is_loaded_by_the_content_key_stored_with_it() {
        let conn = setup_db();
        let persona = PersonaFile {
            name: "Alice".to_owned(),
            persona: "A curious explorer.".to_owned(),
        };
        insert_persona(&conn, "alice", &persona).unwrap();
        assert_eq!(load_picture_key(&conn, "alice").unwrap(), None);

        set_picture(&conn, "alice", b"first").unwrap();
        let first = load_picture_key(&conn, "alice").unwrap().unwrap();
        assert_eq!(first, blake3::hash(b"first").to_hex().to_string());
        assert_eq!(
            load_picture(&conn, "alice", Some(&first)).unwrap(),
            Some(b"first".to_vec())
        );

        set_picture(&conn, "alice", b"second").unwrap();
        let second = load_picture_key(&conn, "alice").unwrap().unwrap();
        assert_ne!(second, first);
        assert_eq!(load_picture(&conn, "alice", Some(&first)).unwrap(), None);
        assert_eq!(
            load_picture(&conn, "alice", None).unwrap(),
            Some(b"second".to_vec())
        );
        update_persona(&conn, "alice", &persona).unwrap();
        assert_eq!(load_picture_key(&conn, "alice").unwrap(), Some(second));

        assert_eq!(load_picture_key(&conn, "ghost").unwrap(), None);
        assert!(matches!(
            load_picture(&conn, "ghost", None),
            Err(DbError::PersonaNotFound { slug }) if slug == "ghost"
        ));
    }

    #[test]
    fn update_and_delete_persona() {
        let conn = setup_db();
        let persona = PersonaFile {
            name: "Alice".to_owned(),
            persona: "A curious explorer.".to_owned(),
        };
        insert_persona(&conn, "alice", &persona).unwrap();

        let updated = PersonaFile {
            name: "Alice Updated".to_owned(),
            persona: "A seasoned adventurer.".to_owned(),
        };
        update_persona(&conn, "alice", &updated).unwrap();

        let loaded = load_persona(&conn, "alice").unwrap();
        assert_eq!(loaded.name, "Alice Updated");
        assert_eq!(loaded.persona, "A seasoned adventurer.");

        delete_persona(&conn, "alice").unwrap();
        assert!(load_persona(&conn, "alice").is_err());
    }
}
