//! External editor integration for character cards and worldbooks.

use std::io::{self, Write as _};
use std::path::Path;
use std::pin::pin;

use adamantine_core::character::CharacterCard;
use adamantine_core::crypto::create_file_restricted;
use adamantine_core::worldinfo::WorldBook;
use adamantine_storage::db::Database;
use anyhow::Result;
use tempfile::TempDir;
use tokio::process::Command;
use tracing::Instrument as _;

/// Opens the character card or World book `name` of `kind` in `$EDITOR` as JSON and saves what
/// the editor leaves. Either is found by its name in any capitalisation and saved in place under
/// its UUID, so a changed name renames it. Errors for an unknown `kind`, when nothing is named
/// `name`, when the editor fails or the JSON does not parse, and when storage refuses the save,
/// such as a rename onto another card's or book's name.
pub async fn handle_edit_command(kind: &str, name: &str, db: &mut Database) -> Result<()> {
    match kind {
        "character" | "char" => edit_character(name, db).await,
        "worldbook" | "book" | "wb" => edit_worldbook(name, db).await,
        _ => anyhow::bail!("Unknown content type: {kind}. Use 'character' or 'worldbook'."),
    }
}

/// Edits the live card named `name` in any capitalisation and saves it in place under its UUID,
/// so a changed name renames it and every session keeps it. Errors when no card has the name,
/// the editor fails, the JSON does not parse, or storage refuses the save, such as a rename onto
/// another card's name, which names that card and leaves both unchanged.
async fn edit_character(name: &str, db: &mut Database) -> Result<()> {
    tracing::debug!(phase = "start", kind = "character", "edit.run");
    let (id, _) = db
        .find_character(name)?
        .ok_or_else(|| anyhow::anyhow!("no character is named {name:?}"))?;
    let card = db.load_character(&id)?;
    let json = serde_json::to_string_pretty(&card)?;
    edit_in_editor(&id.to_string(), &json, |edited| {
        let edited_card: CharacterCard = serde_json::from_str(edited)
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
    })
    .await
}

/// Edits the World book named `name` in any capitalisation as its normalized JSON, which holds
/// no id, and saves it in place under its UUID, so a changed name renames it and every
/// attachment holds. Errors when no book has the name, the editor fails, the JSON does not
/// parse, or storage refuses the save, such as a rename onto another book's name, which leaves
/// both books unchanged.
async fn edit_worldbook(name: &str, db: &Database) -> Result<()> {
    tracing::debug!(phase = "start", kind = "worldbook", "edit.run");
    let found = db
        .find_worldbook(name)?
        .ok_or_else(|| anyhow::anyhow!("no World book is named {name:?}"))?;
    let book = db.get_worldbook(found.id)?;
    let json = serde_json::to_string_pretty(&book)?;
    edit_in_editor(&found.id.to_string(), &json, |edited| {
        let book: WorldBook = serde_json::from_str(edited)
            .map_err(|e| anyhow::anyhow!("Invalid World book JSON: {e}"))?;
        db.save_worldbook(found.id, &book)?;
        tracing::info!(
            kind = "worldbook",
            id = %found.id,
            bytes = edited.len(),
            result = "ok",
            "edit.save"
        );
        eprintln!("Saved World book: {}", book.name.trim());
        Ok(())
    })
    .await
}

/// Hands `json` to `$EDITOR` (default `vi`) as a file named after `stem`, then passes what the
/// editor left to `save`. The file is in a directory of its own in the data directory, readable
/// only by its owner on Unix and by whoever may read the data directory on Windows.
///
/// Text the user typed that cannot be read back or that `save` refuses stays there, and the error
/// names the file. In every other case the directory is removed, with whatever the editor wrote
/// beside the file, before this returns. An editor still open when `admc` is told to stop is left
/// running, so one that recreates missing directories can write the text out again.
///
/// Errors when the file cannot be written or read, when the editor fails to run or exits
/// unsuccessfully, when `save` fails, and when `admc` is told to stop while the editor is open.
pub(crate) async fn edit_in_editor(
    stem: &str,
    json: &str,
    save: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    // Listening starts before the copy exists, so no signal can end the process and leave it.
    let mut stopped = pin!(stop_signal()?);
    let copy = private_dir()?;
    let file_name = format!("{stem}.json");
    let path = copy.path().join(&file_name);
    create_file_restricted(&path)?.write_all(json.as_bytes())?;
    tracing::debug!(phase = "write", result = "ok", path = %path.display(), bytes = json.len(), "edit.temp_file");

    let closed = tokio::select! {
        closed = run_editor(&path) => closed,
        () = &mut stopped => Err(anyhow::anyhow!(
            "stopped while the editor was open; nothing was saved"
        )),
    };
    if let Err(error) = closed {
        remove(copy);
        return Err(error);
    }

    let edited = std::fs::read_to_string(&path);
    let typed = match &edited {
        Ok(text) => text != json,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    };
    let saved = edited.map_err(Into::into).and_then(|text| save(&text));
    match saved {
        Err(error) if typed => Err(error.context(format!(
            "the edit was not saved; your text is in {}",
            copy.keep().join(file_name).display()
        ))),
        saved => {
            remove(copy);
            saved
        }
    }
}

/// A new directory in the data directory that only its owner can enter. Its name is never one an
/// earlier run used.
fn private_dir() -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".edit-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(adamantine_config::data_dir())
}

/// Removes the decrypted `copy`, or warns where it is still on disk.
fn remove(copy: TempDir) {
    let path = copy.path().to_owned();
    match copy.close() {
        Ok(()) => {
            tracing::debug!(phase = "cleanup", result = "ok", path = %path.display(), "edit.temp_file");
        }
        Err(error) => {
            tracing::warn!(phase = "cleanup", result = "error", path = %path.display(), %error, "edit.temp_file");
            eprintln!(
                "Warning: the decrypted copy in {} could not be removed: {error}",
                path.display()
            );
        }
    }
}

/// Runs `$EDITOR`, or `vi` when that is unset or blank, on `path` until it exits. Errors when it does not start or exits unsuccessfully.
async fn run_editor(path: &Path) -> Result<()> {
    let editor = std::env::var("EDITOR")
        .ok()
        .filter(|editor| !editor.trim().is_empty())
        .unwrap_or_else(|| "vi".to_owned());
    let status = shell_command(&editor, path)
        .status()
        .instrument(tracing::info_span!("edit.editor", editor = editor.as_str()))
        .await?;
    if !status.success() {
        tracing::warn!(phase = "exit", result = "error", %status, "edit.editor");
        anyhow::bail!("the editor {editor:?} failed: {status}");
    }
    Ok(())
}

/// The shell running `editor`, a command that may have arguments and quoting of its own, with
/// `path` as its last argument, as Git runs it.
///
/// The trap keeps a Ctrl+C that the editor survives from ending the shell, as it would end dash,
/// the `sh` of Debian and Ubuntu. A trapped signal, unlike an ignored one, still reaches the editor.
#[cfg(unix)]
fn shell_command(editor: &str, path: &Path) -> Command {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!("trap : INT QUIT; {editor} \"$@\""))
        .arg(editor)
        .arg(path);
    command
}

/// The shell running `editor`, a command that may have arguments and quoting of its own, with
/// `path` as its last argument.
#[cfg(windows)]
fn shell_command(editor: &str, path: &Path) -> Command {
    let mut command = Command::new("cmd");
    // `/S` makes cmd drop the outer quotes and keep the rest as written.
    command.raw_arg(format!("/S /C \"{editor} \"{}\"\"", path.display()));
    command
}

/// Resolves when `admc` is told to terminate or its terminal closes. From this call until the
/// process exits, no signal that a terminal or a supervisor sends ends it.
///
/// Ctrl+C and Ctrl+\ never resolve it. They reach the editor too, where they may only stop a
/// command it runs, so whether the edit goes on is left to how the editor exits.
#[cfg(unix)]
fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};

    let left_to_the_editor = [
        signal(SignalKind::interrupt())?,
        signal(SignalKind::quit())?,
    ];
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    Ok(async move {
        let _listening = left_to_the_editor;
        tokio::select! {
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
    })
}

/// Resolves when the console closes, which a logoff or a shutdown also does. Until the future is
/// dropped, no console event ends the process.
///
/// Ctrl+C and Ctrl+Break never resolve it. They reach the editor too, where they may only stop a
/// command it runs, so whether the edit goes on is left to how the editor exits.
#[cfg(windows)]
fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};

    let left_to_the_editor = (ctrl_c()?, ctrl_break()?);
    let mut close = ctrl_close()?;
    Ok(async move {
        let _listening = left_to_the_editor;
        close.recv().await;
    })
}
