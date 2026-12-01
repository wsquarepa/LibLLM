//! `admc db dump <path>`: write a decrypted SQLite database to the given path.

use std::path::Path;

use rusqlite::Connection;
use zeroize::Zeroizing;

use adamantine_core::crypto::chmod_0600;
use anyhow::{Context, Result};

use super::{DbContext, confirm_yes};
use crate::exit;
use crate::paths::append_suffix;

pub fn run(ctx: &DbContext, yes: bool, path: &Path) -> Result<()> {
    if path.exists() && !yes {
        let prompt = format!("Overwrite {}?", path.display());
        if !confirm_yes(&prompt)? {
            std::process::exit(exit::USER_DECLINED);
        }
    }

    let tmp_path = append_suffix(path, ".tmp");
    if tmp_path.exists() {
        std::fs::remove_file(&tmp_path)
            .with_context(|| format!("failed to remove stale tmp file: {}", tmp_path.display()))?;
    }

    let result = (|| -> Result<()> {
        let key = ctx.keys.as_ref().map(|keys| keys.db_key());
        let mut source =
            reqwest::Url::from_file_path(std::path::absolute(&ctx.db_path)?).map_err(|()| {
                anyhow::anyhow!("cannot represent {} as a file URI", ctx.db_path.display())
            })?;
        source.set_query(Some("mode=ro"));
        // SQLCipher inherits the main database's open flags for ATTACH. Make the dump
        // the main database so the source can be attached with read-only flags.
        let destination = Connection::open(&tmp_path).context("failed to open dump destination")?;
        chmod_0600(&tmp_path)
            .with_context(|| format!("failed to restrict permissions: {}", tmp_path.display()))?;
        let key = key.map_or_else(
            || Zeroizing::new(String::new()),
            |key| Zeroizing::new(format!("x'{}'", *key.hex())),
        );
        destination
            .execute(
                "ATTACH DATABASE ?1 AS source KEY ?2",
                (source.as_str(), key.as_str()),
            )
            .with_context(|| {
                format!(
                    "failed to attach database for dump: {}",
                    ctx.db_path.display()
                )
            })?;
        let found = adamantine_storage::db::migrations::schema_version_in(&destination, "source")?;
        let current = adamantine_storage::db::CURRENT_VERSION;
        if found < current {
            return Err(adamantine_storage::DbError::SchemaOutdated {
                path: ctx.db_path.clone(),
                found,
                current,
            }
            .into());
        }
        destination
            .execute_batch("SELECT sqlcipher_export('main', 'source');")
            .context("failed to export database")?;
        Ok(())
    })();

    match result {
        Ok(()) => {
            std::fs::rename(&tmp_path, path).with_context(|| {
                format!(
                    "failed to rename {} to {}",
                    tmp_path.display(),
                    path.display()
                )
            })?;
            chmod_0600(path)
                .with_context(|| format!("failed to restrict permissions: {}", path.display()))?;
            eprintln!("Wrote decrypted database to {}", path.display());
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}
