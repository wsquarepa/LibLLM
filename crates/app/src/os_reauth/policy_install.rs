//! Installing the polkit policy file that the Linux check asks about, for a tarball or AppImage
//! install that has no package to put it in the system polkit actions directory.

use std::fmt;
use std::io;
use std::sync::Arc;

use thiserror::Error;

/// Why the policy file was not installed. The message is shown to the user.
#[derive(Debug, Error)]
pub enum PolicyInstallError {
    /// There is no `pkexec` to run the install as an administrator, so only the manual steps
    /// can install it.
    #[error("pkexec is not on PATH")]
    NoPkexec,
    /// `pkexec` ran and failed: the administrator authentication was cancelled or refused, or
    /// the copy failed. `code` is `None` when a signal ended it.
    #[error("pkexec exited with {}: {stderr}", exit_description(*.code))]
    Failed { code: Option<i32>, stderr: String },
    /// The policy file could not be written to the temporary file `pkexec` copies.
    #[error("the policy file could not be staged for pkexec")]
    Stage(#[source] io::Error),
    /// `pkexec` is on `PATH` but could not be started.
    #[error("pkexec could not be started")]
    Spawn(#[source] io::Error),
}

fn exit_description(code: Option<i32>) -> String {
    code.map_or_else(|| "no status".to_owned(), |code| format!("status {code}"))
}

/// Puts the polkit policy file in the system polkit actions directory, asking for administrator
/// authentication.
pub trait PolicyInstaller: Send + Sync + fmt::Debug {
    /// Whether [`PolicyInstaller::install`] can run here, found without running it: `false` when
    /// there is no `pkexec` on `PATH`, so only the manual steps can install the file.
    fn can_run(&self) -> bool;

    /// Installs the file. Blocks until the administrator authentication is answered, so call it
    /// off the UI thread.
    fn install(&self) -> Result<(), PolicyInstallError>;
}

/// The installer of this platform: `pkexec` on Linux, and none where the check needs
/// no policy file.
pub fn for_this_platform() -> Option<Arc<dyn PolicyInstaller>> {
    #[cfg(target_os = "linux")]
    let installer: Option<Arc<dyn PolicyInstaller>> =
        Some(Arc::new(super::pkexec::PkexecInstaller));
    #[cfg(not(target_os = "linux"))]
    let installer = None;
    installer
}
