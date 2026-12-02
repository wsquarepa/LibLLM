//! v18 keys World books by UUID (ADR-0018) and rebuilds the session attachments on those keys.
//!
//! Each book's UUID is derived from its 3.x slug, so a restored backup from before this migration
//! migrates to the same UUIDs and the `config.toml` global list still resolves. 3.x stored either
//! a book's slug or its name as an attachment; both resolve through the 3.x slug rule. An
//! attachment that names no book never injected, so it is dropped, and the drops are counted in
//! one warning.

use std::collections::HashSet;

use adamantine_core::text::folded_name;
use adamantine_core::worldinfo::migrated_worldbook_id;
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 18;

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
        context: "failed to rebuild the world book tables keyed by UUID".to_owned(),
        source,
    })?;

    let mut ids = HashSet::new();
    for book in &books {
        let id = migrated_worldbook_id(&book.slug);
        let name = book.name.trim();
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
            context: format!("failed to key the world book {:?} by UUID {id}", book.slug),
            source,
        })?;
        ids.insert(id);
    }

    let dropped = attach(conn, &attachments, &ids)?;
    if dropped > 0 {
        tracing::warn!(dropped, "worldbook_migration.attachments_dropped");
    }
    Ok(())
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
        let id = migrated_worldbook_id(legacy_name);
        if !ids.contains(&id) {
            dropped += 1;
            continue;
        }
        if !written.insert((session_id.as_str(), id)) {
            continue;
        }
        conn.execute(
            "INSERT INTO session_worldbooks (session_id, worldbook_id) VALUES (?1, ?2)",
            params![session_id, id.to_string()],
        )
        .map_err(|source| DbError::Query {
            context: format!("failed to attach world book {id} to session {session_id}"),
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
        context: format!("failed to read the 3.x world books: {sql}"),
        source,
    })
}
