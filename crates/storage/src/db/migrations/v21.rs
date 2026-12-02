//! v21 keys World books by UUID (ADR-0018) and rebuilds the session attachments on those keys.
//!
//! Each book's UUID is derived from its stored 3.x slug verbatim, so a restored backup from
//! before this migration migrates to the same UUIDs and the `config.toml` global list still
//! resolves. 3.x stored either a book's slug or its name as an attachment; each resolves as
//! [`legacy_worldbook_id`] says. An attachment that names no book never injected, so it is
//! dropped, and the drops are counted in one warning.
//!
//! The 3.x file-to-database tool keyed books by raw file stem, so, as ADR-0018 records for World
//! books, two rows can share a folded name, and a name can be blank. A blank name becomes the
//! book's old slug, trimmed, and a name whose folded form an earlier row already has gets the first free
//! " (2)", " (3)" suffix; the renames are counted in one warning.

use std::collections::HashSet;

use adamantine_core::text::{first_free_name, folded_name};
use adamantine_core::worldinfo::{WORLDBOOK_KIND, legacy_worldbook_id};
use rusqlite::{Connection, params};
use uuid::Uuid;

use super::migrated_id;
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 21;

struct LegacyBook {
    slug: String,
    name: String,
    entries: String,
    created_at: String,
    updated_at: String,
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    let books = read_rows(
        conn,
        "SELECT slug, name, entries, created_at, updated_at FROM worldbooks ORDER BY rowid",
        |row| {
            Ok(LegacyBook {
                slug: row.get(0)?,
                name: row.get(1)?,
                entries: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        },
    )?;
    let attachments: Vec<(String, String)> = read_rows(
        conn,
        "SELECT session_id, worldbook_slug FROM session_worldbooks ORDER BY rowid",
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;

    conn.execute_batch(
        "DROP TABLE session_worldbooks;
         DROP TABLE worldbooks;
         CREATE TABLE worldbooks (
             id TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             name_key TEXT NOT NULL,
             entries TEXT NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );
         CREATE UNIQUE INDEX idx_worldbooks_name_key ON worldbooks(name_key);
         CREATE TABLE session_worldbooks (
             session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             worldbook_id TEXT NOT NULL REFERENCES worldbooks(id) ON DELETE CASCADE,
             PRIMARY KEY (session_id, worldbook_id)
         );
         CREATE INDEX idx_session_worldbooks_worldbook ON session_worldbooks(worldbook_id);",
    )
    .map_err(|source| DbError::Query {
        context: "failed to rebuild the World book tables keyed by UUID".to_owned(),
        source,
    })?;

    let (names, renamed) = distinct_names(&books);
    let mut ids = HashSet::new();
    for (book, name) in books.iter().zip(&names) {
        let id = migrated_id(WORLDBOOK_KIND, &book.slug);
        conn.execute(
            "INSERT INTO worldbooks (id, name, name_key, entries, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id.to_string(),
                name,
                folded_name(name),
                book.entries,
                book.created_at,
                book.updated_at
            ],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to key the World book {:?} by UUID {id}", book.slug),
            source,
        })?;
        ids.insert(id);
    }
    if renamed > 0 {
        tracing::warn!(renamed, "worldbook_migration.names_suffixed");
    }

    let dropped = attach(conn, &attachments, &ids)?;
    if dropped > 0 {
        tracing::warn!(dropped, "worldbook_migration.attachments_dropped");
    }
    Ok(())
}

/// The name each of `books` is stored under, in row order: its name trimmed, or its old slug
/// trimmed when that leaves nothing, with the first " (2)", " (3)" suffix whose folded form no earlier book has
/// when its own folded form is taken. Returns the names and how many were suffixed.
fn distinct_names(books: &[LegacyBook]) -> (Vec<String>, usize) {
    let mut taken = HashSet::new();
    let mut renamed = 0;
    let names = books
        .iter()
        .map(|book| {
            let base = match book.name.trim() {
                "" => book.slug.trim(),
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

/// Stores each `(session, 3.x name)` attachment under the UUID of the book in `ids` it names,
/// once per session and book. Returns how many name no book.
fn attach(
    conn: &Connection,
    attachments: &[(String, String)],
    ids: &HashSet<Uuid>,
) -> Result<usize> {
    let mut dropped = 0;
    let mut written = HashSet::new();
    for (session_id, legacy_name) in attachments {
        let Some(id) = legacy_worldbook_id(legacy_name, ids) else {
            dropped += 1;
            continue;
        };
        if !written.insert((session_id.as_str(), id)) {
            continue;
        }
        conn.execute(
            "INSERT INTO session_worldbooks (session_id, worldbook_id) VALUES (?1, ?2)",
            params![session_id, id.to_string()],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to attach World book {id} to session {session_id}"),
            source,
        })?;
    }
    Ok(dropped)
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
        context: format!("failed to read the 3.x World books: {sql}"),
        source,
    })
}
