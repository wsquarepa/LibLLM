//! `admc db dump <path>`: write a decrypted SQLite database to the given path.

use std::path::Path;

use adamantine_storage::db::export::{ExportCancel, export_database, refuse_source_as_destination};
use anyhow::Result;

use super::DbContext;
use crate::exit;

pub fn run(ctx: &DbContext, yes: bool, path: &Path) -> Result<()> {
    refuse_source_as_destination(&ctx.db_path, path)?;
    if path.exists() && !yes {
        let prompt = format!("Overwrite {}?", path.display());
        if !crate::interactive::confirm_yes(&prompt)? {
            std::process::exit(exit::USER_DECLINED);
        }
    }

    let key = ctx.keys.as_ref().map(|keys| keys.db_key());
    export_database(&ctx.db_path, key, path, &ExportCancel::default())?;
    eprintln!("Wrote decrypted database to {}", path.display());
    Ok(())
}
