//! `admc preset`: the presets stored in the database, and what the desktop app remembers about
//! them.

use adamantine_app::server_template;
use adamantine_storage::db::Database;

use crate::cli::PresetCommand;

/// Runs `command` against `db`, which the caller opened for writing under the writer lock.
pub(crate) fn dispatch(command: &PresetCommand, db: &Database) -> anyhow::Result<()> {
    match command {
        PresetCommand::ForgetDismissals => {
            let forgotten = server_template::forget_dismissals(db)?;
            let noun = if forgotten == 1 {
                "suggestion"
            } else {
                "suggestions"
            };
            println!("Forgot {forgotten} dismissed template {noun}.");
        }
    }
    Ok(())
}
