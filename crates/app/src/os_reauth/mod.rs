//! OS re-authentication: an operating-system identity check that a gated remembered device runs
//! before its key set opens the data directory (ADR-0026). It is a UI gate, not encryption.
//!
//! Implementations: `PolkitAuthenticator` on Linux, `LocalAuthenticationAuthenticator` on
//! macOS, `WindowsHelloAuthenticator` on Windows, [`UnsupportedOsAuthenticator`] for a build with
//! no check for its platform and, for tests, [`ScriptedAuthenticator`].

#[cfg(any(target_os = "macos", test))]
mod la_error;
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the LocalAuthentication binding's methods are all unsafe fn"
)]
mod local_authentication;
#[cfg(target_os = "linux")]
mod pkexec;
pub mod policy_install;
#[cfg(target_os = "linux")]
mod polkit;
#[cfg(any(windows, test))]
mod user_consent;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the Windows Hello interop and the console and window lookups are unsafe fn"
)]
mod windows_hello;

use std::fmt;
use std::num::NonZeroIsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use thiserror::Error;

/// The message of [`OsReauthError::Cancelled`], which errors that wrap an outcome repeat.
pub(crate) const CANCELLED: &str = "OS re-authentication was cancelled";
/// The message of [`OsReauthError::Denied`].
pub(crate) const DENIED: &str = "OS re-authentication was denied";
/// The message of [`OsReauthError::Unavailable`], before its reason.
pub(crate) const UNAVAILABLE: &str = "OS re-authentication is unavailable";

/// Why the check did not let the user through. The message is shown to the user.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum OsReauthError {
    /// The user dismissed the prompt.
    #[error("{CANCELLED}")]
    Cancelled,
    /// The operating system refused the user's identity.
    #[error("{DENIED}")]
    Denied,
    /// The check cannot run here, for example with no polkit agent or no Windows Hello set up.
    #[error("{UNAVAILABLE}: {reason}")]
    Unavailable { reason: String },
}

/// Whether the check can run on this system. Each unavailable case carries the reason to show
/// the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    Unavailable {
        reason: String,
    },
    /// polkit answers but has not registered the action the check asks about, so installing the
    /// policy file through [`policy_install`] makes the check available. Only polkit reports it.
    PolkitActionMissing {
        reason: String,
    },
}

/// The operating system's identity check.
pub trait OsAuthenticator: Send + Sync + fmt::Debug {
    /// The name of the check, such as `polkit`, for logs.
    fn mechanism(&self) -> &'static str;

    /// Whether [`OsAuthenticator::authenticate`] can run here, without prompting.
    fn availability(&self) -> Availability;

    /// Asks the user to prove their identity. Blocks until they answer, so call it off the UI
    /// thread. `Ok(())` means they passed.
    fn authenticate(&self) -> Result<(), OsReauthError>;
}

/// The window that owns the check's prompt. Only Windows Hello's prompt needs an owner; the
/// other platforms' checks ignore it.
#[derive(Clone, Debug)]
pub enum PromptOwner {
    /// The window of the terminal the process runs in: its console window, else the foreground
    /// window. For `admc`.
    Terminal,
    /// The desktop app's window, recorded in the slot once it opens.
    AppWindow(AppWindowSlot),
}

/// Where the desktop app records its window for [`PromptOwner::AppWindow`], once the window
/// exists. Until then, and on a platform that never records one, a check that needs it reports
/// itself unavailable rather than showing a prompt no window owns. Clones share the slot.
#[derive(Clone, Debug, Default)]
pub struct AppWindowSlot(Arc<OnceLock<NonZeroIsize>>);

impl AppWindowSlot {
    /// Records the window's Win32 handle (`HWND`). The app has one window for its whole run, so
    /// a later call is ignored.
    pub fn record_win32_handle(&self, hwnd: NonZeroIsize) {
        let _already_recorded = self.0.set(hwnd);
    }

    /// The recorded Win32 handle, if the window has opened.
    pub fn win32_handle(&self) -> Option<NonZeroIsize> {
        self.0.get().copied()
    }
}

/// The check of this platform: polkit on Linux, LocalAuthentication on macOS, Windows Hello with
/// its prompt owned by `owner` on Windows, and [`UnsupportedOsAuthenticator`] on a platform this
/// build has no check for.
pub fn for_this_platform(
    #[cfg_attr(
        not(windows),
        expect(
            unused_variables,
            reason = "only Windows Hello's prompt needs an owner window"
        )
    )]
    owner: PromptOwner,
) -> Arc<dyn OsAuthenticator> {
    #[cfg(target_os = "linux")]
    let authenticator = polkit::PolkitAuthenticator;
    #[cfg(target_os = "macos")]
    let authenticator = local_authentication::LocalAuthenticationAuthenticator;
    #[cfg(windows)]
    let authenticator = windows_hello::WindowsHelloAuthenticator::new(owner);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let authenticator = UnsupportedOsAuthenticator;
    Arc::new(authenticator)
}

const UNSUPPORTED_REASON: &str = "this build has no OS re-authentication for this platform";

/// The authenticator of a build with no check for its platform: always unavailable, so a gated
/// entry falls through to the next key source.
#[derive(Debug, Default)]
pub struct UnsupportedOsAuthenticator;

impl OsAuthenticator for UnsupportedOsAuthenticator {
    fn mechanism(&self) -> &'static str {
        "unsupported"
    }

    fn availability(&self) -> Availability {
        Availability::Unavailable {
            reason: UNSUPPORTED_REASON.to_owned(),
        }
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        Err(OsReauthError::Unavailable {
            reason: UNSUPPORTED_REASON.to_owned(),
        })
    }
}

/// An authenticator that gives one scripted answer instead of prompting, for tests. It counts
/// its checks, because each one is a prompt the user would see.
#[derive(Debug)]
pub struct ScriptedAuthenticator {
    outcome: Result<(), OsReauthError>,
    checks: AtomicUsize,
}

impl ScriptedAuthenticator {
    /// Lets the user through on every check.
    pub fn passing() -> Self {
        Self {
            outcome: Ok(()),
            checks: AtomicUsize::new(0),
        }
    }

    /// Fails every check with `error`. With [`OsReauthError::Unavailable`] it also reports itself
    /// unavailable for the same reason.
    pub fn failing(error: OsReauthError) -> Self {
        Self {
            outcome: Err(error),
            checks: AtomicUsize::new(0),
        }
    }

    /// How many times [`OsAuthenticator::authenticate`] ran.
    pub fn checks(&self) -> usize {
        self.checks.load(Ordering::SeqCst)
    }
}

impl OsAuthenticator for ScriptedAuthenticator {
    fn mechanism(&self) -> &'static str {
        "scripted"
    }

    fn availability(&self) -> Availability {
        match &self.outcome {
            Err(OsReauthError::Unavailable { reason }) => Availability::Unavailable {
                reason: reason.clone(),
            },
            Ok(()) | Err(OsReauthError::Cancelled | OsReauthError::Denied) => {
                Availability::Available
            }
        }
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        self.outcome.clone()
    }
}
