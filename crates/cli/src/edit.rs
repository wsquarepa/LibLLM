//! External editor integration for character cards and worldbooks.

use adamantine_core::character::CharacterCard;
use adamantine_core::worldinfo::WorldBook;
use adamantine_storage::db::Database;
use anyhow::Result;
use std::io::Write;

/// Opens the character card or World book `name` of `kind` in `$EDITOR` as JSON and saves what
/// the editor leaves. Either is found by its name in any capitalisation and saved in place under
/// its UUID, so a changed name renames it. Errors for an unknown `kind`, when nothing is named
/// `name`, when the editor fails or the JSON does not parse, and when storage refuses the save,
/// such as a rename onto another card's or book's name.
pub fn handle_edit_command(kind: &str, name: &str, db: &mut Database) -> Result<()> {
    match kind {
        "character" | "char" => edit_character(name, db),
        "worldbook" | "book" | "wb" => edit_worldbook(name, db),
        _ => anyhow::bail!("Unknown content type: {kind}. Use 'character' or 'worldbook'."),
    }
}

/// Edits the live card named `name` in any capitalisation and saves it in place under its UUID,
/// so a changed name renames it and every session keeps it. Errors when no card has the name,
/// the editor fails, the JSON does not parse, or storage refuses the save, such as a rename onto
/// another card's name, which names that card and leaves both unchanged.
fn edit_character(name: &str, db: &mut Database) -> Result<()> {
    tracing::debug!(phase = "start", kind = "character", "edit.run");
    let (id, _) = db
        .find_character(name)?
        .ok_or_else(|| anyhow::anyhow!("no character is named {name:?}"))?;
    let card = db.load_character(&id)?;
    let edited = edit_in_editor(&id.to_string(), &serde_json::to_string_pretty(&card)?)?;
    let edited_card: CharacterCard = serde_json::from_str(&edited)
        .map_err(|e| anyhow::anyhow!("Invalid character JSON: {e}"))?;
    db.update_character(&id, &edited_card)?;
    tracing::info!(
        kind = "character",
        %id,
        renamed = edited_card.name.trim() != card.name,
        bytes = edited.len(),
        result = "ok",
        "edit.save"
    );
    eprintln!("Saved character: {}", edited_card.name.trim());
    Ok(())
}

/// Edits the World book named `name` in any capitalisation as its normalized JSON, which holds
/// no id, and saves it in place under its UUID, so a changed name renames it and every
/// attachment holds. Errors when no book has the name, the editor fails, the JSON does not
/// parse, or storage refuses the save, such as a rename onto another book's name, which leaves
/// both books unchanged.
fn edit_worldbook(name: &str, db: &Database) -> Result<()> {
    tracing::debug!(phase = "start", kind = "worldbook", "edit.run");
    let found = db
        .find_worldbook(name)?
        .ok_or_else(|| anyhow::anyhow!("no World book is named {name:?}"))?;
    let book = db.get_worldbook(found.id)?;
    let edited = edit_in_editor(&found.id.to_string(), &serde_json::to_string_pretty(&book)?)?;
    let book: WorldBook = serde_json::from_str(&edited)
        .map_err(|e| anyhow::anyhow!("Invalid worldbook JSON: {e}"))?;
    db.save_worldbook(found.id, &book)?;
    tracing::info!(
        kind = "worldbook",
        id = %found.id,
        bytes = edited.len(),
        result = "ok",
        "edit.save"
    );
    eprintln!("Saved worldbook: {}", book.name.trim());
    Ok(())
}

/// Writes `json` to a private temporary file named after `stem` in the data directory, runs
/// `$EDITOR` (default `vi`) on it, and returns what the editor left. The file is removed either
/// way. Errors when the file cannot be written or read, or the editor fails to run or exits
/// unsuccessfully.
pub(crate) fn edit_in_editor(stem: &str, json: &str) -> Result<String> {
    let temp_dir = adamantine_config::data_dir();
    let temp_path = temp_dir.join(format!(".edit-{stem}.json"));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&temp_path)?;
    file.write_all(json.as_bytes())?;
    drop(file);
    tracing::debug!(phase = "write", result = "ok", path = %temp_path.display(), bytes = json.len(), "edit.temp_file");

    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_owned());
    let status = adamantine_core::timed_result!(describe = crate::anyhow_chain;
        tracing::Level::INFO,
        "edit.editor",
        editor = editor.as_str() ;
        {
            std::process::Command::new(&editor)
                .arg(&temp_path)
                .status()
                .map_err(anyhow::Error::from)
        }
    )?;

    if !status.success() {
        let exit_code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "none".to_owned());
        tracing::warn!(
            phase = "exit",
            result = "error",
            exit_code = exit_code.as_str(),
            "edit.editor"
        );
        let cleanup = std::fs::remove_file(&temp_path);
        tracing::debug!(phase = "cleanup", result = if cleanup.is_ok() { "ok" } else { "error" }, path = %temp_path.display(), "edit.temp_file");
        anyhow::bail!("Editor exited with non-zero status");
    }

    let edited = std::fs::read_to_string(&temp_path)?;
    let cleanup = std::fs::remove_file(&temp_path);
    tracing::debug!(phase = "cleanup", result = if cleanup.is_ok() { "ok" } else { "error" }, path = %temp_path.display(), "edit.temp_file");
    Ok(edited)
}
