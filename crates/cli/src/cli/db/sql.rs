//! `admc db sql <query>`: one-shot SQL runner.

use std::io::{self, Write};

use adamantine_app::data_dir::open_database;
use adamantine_storage::db::Database;
use anyhow::{Context, Result};

use super::DbContext;
use super::format::Format;
use super::parser::{is_single_statement, touches_query_only_pragma};

pub fn run(ctx: &DbContext, write: bool, format: &str, query: &str) -> Result<()> {
    if !is_single_statement(query) {
        anyhow::bail!(
            "db sql accepts a single statement; use db shell or .read for multi-statement scripts"
        );
    }
    if !write && touches_query_only_pragma(query) {
        anyhow::bail!(
            "PRAGMA query_only cannot be modified in read-only mode; \
             use --write to enable writes"
        );
    }

    let format = Format::parse(format)
        .with_context(|| format!("unknown format: {format} (expected: table, pipe, csv, json)"))?;

    let key = ctx.keys.as_ref().map(|keys| keys.db_key());
    // Only --write holds the writer lock, which migrating the schema needs.
    let db = if write {
        open_database(&ctx.data_dir, key)?
    } else {
        Database::open_for_reading(&ctx.db_path, key)?
    };
    if !write {
        db.execute_batch("PRAGMA query_only = ON;")
            .context("failed to engage query_only mode")?;
    }

    let rows = db.execute_query(query)?;
    if rows.headers.is_empty() {
        let affected = db.changes();
        eprintln!("{affected} row(s) affected");
    } else {
        let formatter = format.formatter();
        let output = formatter.format(&rows.headers, &rows.rows, true);
        io::stdout()
            .write_all(output.as_bytes())
            .context("failed to write output")?;
    }
    Ok(())
}
