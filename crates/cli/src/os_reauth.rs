//! The OS re-authentication `admc` runs for a gated remembered device (ADR-0026).

use adamantine_app::os_reauth::{Availability, OsAuthenticator, OsReauthError};

const NO_TERMINAL_REASON: &str = "stdin is not a terminal";

/// The check of a run whose stdin is not a terminal: always unavailable, so a script never
/// raises a desktop prompt or waits on one, and goes on to the next key source instead.
#[derive(Debug)]
pub(crate) struct NoTerminalAuthenticator;

impl OsAuthenticator for NoTerminalAuthenticator {
    fn mechanism(&self) -> &'static str {
        "no-terminal"
    }

    fn availability(&self) -> Availability {
        Availability::Unavailable {
            reason: NO_TERMINAL_REASON.to_owned(),
        }
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        Err(OsReauthError::Unavailable {
            reason: NO_TERMINAL_REASON.to_owned(),
        })
    }
}
