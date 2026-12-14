//! `admc db dump <path>`: write a decrypted SQLite database to the given path.

use std::path::Path;

use adamantine_storage::db::export::{ExportCancel, export_database, refuse_source_as_destination};
use anyhow::Result;

use super::DbContext;
use crate::data_dir::head_with_the_way_back;
use crate::exit;
use crate::interactive::{DefaultAnswer, ask};

pub fn run(ctx: &DbContext, yes: bool, path: &Path) -> Result<()> {
    refuse_source_as_destination(&ctx.db_path, path)?;
    if path.exists() && !yes {
        let prompt = format!("Overwrite {}?", path.display());
        if !ask(&prompt, DefaultAnswer::No)? {
            std::process::exit(exit::USER_DECLINED);
        }
    }

    let key = ctx.keys.as_ref().map(|keys| keys.db_key());
    export_database(&ctx.db_path, key, path, &ExportCancel::default())
        .map_err(|error| head_with_the_way_back(&ctx.data_dir, error.into()))?;
    eprintln!("Wrote decrypted database to {}", path.display());
    Ok(())
}
