//! The OS re-authentication `admc` runs for a gated remembered device (ADR-0026).

#[cfg(target_os = "linux")]
mod pkttyagent;

use std::sync::Arc;

use adamantine_app::os_reauth::{self, Availability, OsAuthenticator, OsReauthError, PromptOwner};

const NO_TERMINAL_REASON: &str = "stdin is not a terminal";

/// The OS check `admc` runs while stdin is a terminal: the platform's, with its prompt owned by
/// the terminal's window on Windows, and with polkit's text agent started beside it on Linux so
/// that a terminal or SSH login can answer.
pub(crate) fn for_admc() -> Arc<dyn OsAuthenticator> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(pkttyagent::WithTextAgent(os_reauth::for_this_platform(
            PromptOwner::Terminal,
        )))
    }
    #[cfg(not(target_os = "linux"))]
    {
        os_reauth::for_this_platform(PromptOwner::Terminal)
    }
}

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
