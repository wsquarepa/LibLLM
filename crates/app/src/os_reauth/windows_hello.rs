//! OS re-authentication through Windows Hello: `UserConsentVerifier`'s window-owned request,
//! `IUserConsentVerifierInterop::RequestVerificationForWindowAsync`, which Windows 11 (build
//! 22000 or later) provides. The prompt is always owned by a window, the app's or, for `admc`,
//! the terminal's; with none to own it the check is unavailable instead of showing it unowned.
//!
//! The calling thread needs no WinRT set-up: when it has no COM apartment, `windows-core` joins
//! the process's implicit multithreaded apartment as it loads the factory. Call it from such a
//! thread or one in the multithreaded apartment, such as a tokio blocking thread or `admc`'s main
//! thread, never from a single-threaded apartment like the UI thread, which waiting on the
//! request would block.
//!
//! The interop and the console and window lookups are `unsafe fn`s in the binding, so this
//! module is one of the places the workspace's `unsafe_code` lint is expected; each call states
//! its invariant.

use std::ffi::c_void;
use std::num::NonZeroIsize;

use adamantine_core::text::error_chain;
use thiserror::Error;
use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{HSTRING, factory};
use windows_future::IAsyncOperation;

use super::user_consent;
use super::{Availability, OsAuthenticator, OsReauthError, PromptOwner};

/// What the prompt says the check is for.
const MESSAGE: &str = "Use the remembered key to open your sessions";

/// Why Windows Hello could not be asked. Its message, with its sources, is the reason the check
/// is unavailable.
#[derive(Debug, Error)]
enum WindowsHelloError {
    #[error("the app window that owns the Windows Hello prompt is not open")]
    NoAppWindow,
    #[error("no console or foreground window can own the Windows Hello prompt")]
    NoTerminalWindow,
    #[error("Windows Hello's window-owned prompt needs Windows 11 (build 22000 or later)")]
    NoInterop(#[source] windows::core::Error),
    #[error("Windows Hello's availability check failed")]
    CheckAvailability(#[source] windows::core::Error),
    #[error("Windows Hello's prompt failed to start")]
    StartPrompt(#[source] windows::core::Error),
    #[error("Windows Hello's prompt failed")]
    Prompt(#[source] windows::core::Error),
}

/// Windows Hello through `UserConsentVerifier`, its prompt owned by the [`PromptOwner`] chosen
/// at construction.
#[derive(Debug)]
pub struct WindowsHelloAuthenticator {
    owner: PromptOwner,
}

impl WindowsHelloAuthenticator {
    pub fn new(owner: PromptOwner) -> Self {
        Self { owner }
    }

    /// The window to own the prompt, or why there is none.
    fn owner_window(&self) -> Result<HWND, WindowsHelloError> {
        match &self.owner {
            PromptOwner::AppWindow(slot) => slot
                .win32_handle()
                .map(hwnd)
                .ok_or(WindowsHelloError::NoAppWindow),
            PromptOwner::Terminal => terminal_window().ok_or(WindowsHelloError::NoTerminalWindow),
        }
    }

    fn check_availability(&self) -> Result<Availability, WindowsHelloError> {
        self.owner_window()?;
        interop()?;
        let availability = UserConsentVerifier::CheckAvailabilityAsync()
            .and_then(|operation| operation.join())
            .map_err(WindowsHelloError::CheckAvailability)?;
        Ok(user_consent::availability(availability.0))
    }

    fn verify(&self) -> Result<UserConsentVerificationResult, WindowsHelloError> {
        let owner = self.owner_window()?;
        let interop = interop()?;
        let message = HSTRING::from(MESSAGE);
        // SAFETY: `owner` is a window handle, which the OS validates rather than dereferences,
        // and `message` outlives the call. The result type is the
        // `IAsyncOperation<UserConsentVerificationResult>` the interop documents, so the IID the
        // binding requests from it matches the object returned.
        let request: IAsyncOperation<UserConsentVerificationResult> =
            unsafe { interop.RequestVerificationForWindowAsync(owner, &message) }
                .map_err(WindowsHelloError::StartPrompt)?;
        request.join().map_err(WindowsHelloError::Prompt)
    }
}

impl OsAuthenticator for WindowsHelloAuthenticator {
    fn mechanism(&self) -> &'static str {
        "windows-hello"
    }

    fn availability(&self) -> Availability {
        self.check_availability()
            .unwrap_or_else(|error| Availability::Unavailable {
                reason: error_chain(&error),
            })
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        let result = self.verify().map_err(|error| OsReauthError::Unavailable {
            reason: error_chain(&error),
        })?;
        user_consent::verification_outcome(result.0)
    }
}

fn hwnd(handle: NonZeroIsize) -> HWND {
    HWND(handle.get() as *mut c_void)
}

/// The interop's factory, which only Windows 11 (build 22000 or later) provides.
fn interop() -> Result<IUserConsentVerifierInterop, WindowsHelloError> {
    factory::<UserConsentVerifier, IUserConsentVerifierInterop>()
        .map_err(WindowsHelloError::NoInterop)
}

/// The console window, else the foreground window, so the prompt sits over the terminal `admc`
/// runs in. The release gates check that this owns the prompt in both Windows Terminal and a
/// classic console.
fn terminal_window() -> Option<HWND> {
    // SAFETY: `GetConsoleWindow` takes no arguments and returns null when the process has no
    // console.
    let console = unsafe { GetConsoleWindow() };
    if !console.is_invalid() {
        return Some(console);
    }
    // SAFETY: `GetForegroundWindow` takes no arguments and returns null when no window is in the
    // foreground.
    let foreground = unsafe { GetForegroundWindow() };
    (!foreground.is_invalid()).then_some(foreground)
}
