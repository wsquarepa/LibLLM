//! The Linux [`PolicyInstaller`]: `pkexec` copies the embedded policy file into the system
//! polkit actions directory as root.

use std::io;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::NamedTempFile;

use super::policy_install::{PolicyInstallError, PolicyInstaller};
use super::polkit::POLICY;

const PKEXEC: &str = "pkexec";
/// An absolute path, because `pkexec` resolves a bare program name through the caller's `PATH`
/// and would run as root whatever `install` comes first there.
const INSTALL: &str = "/usr/bin/install";
const DESTINATION: &str = "/usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy";

/// Writes the embedded policy file to a private temporary file, which `pkexec` then copies as
/// root.
fn staged_policy() -> io::Result<NamedTempFile> {
    let mut staged = tempfile::Builder::new()
        .prefix("dev.wsquarepa.Adamantine.")
        .suffix(".policy")
        .tempfile()?;
    staged.write_all(POLICY.as_bytes())?;
    staged.flush()?;
    Ok(staged)
}

/// `pkexec /usr/bin/install -m 644 <source> <system actions directory>/<file>`. `pkexec` asks
/// for administrator authentication through the stock `org.freedesktop.policykit.exec` action.
fn install_command(source: &Path) -> Command {
    let mut command = Command::new(PKEXEC);
    command
        .arg(INSTALL)
        .args(["-m", "644"])
        .arg(source)
        .arg(DESTINATION);
    command
}

/// What running `pkexec` came to. A `pkexec` that could not be found is not on `PATH`.
fn result_of(ran: io::Result<Output>) -> Result<(), PolicyInstallError> {
    let output = ran.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => PolicyInstallError::NoPkexec,
        _ => PolicyInstallError::Io(error),
    })?;
    if output.status.success() {
        return Ok(());
    }
    Err(PolicyInstallError::Failed {
        code: output.status.code(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}

/// Installs the embedded policy file through `pkexec`.
#[derive(Debug, Default)]
pub struct PkexecInstaller;

impl PolicyInstaller for PkexecInstaller {
    fn install(&self) -> Result<(), PolicyInstallError> {
        let staged = staged_policy()?;
        result_of(install_command(staged.path()).output())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::io;
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::Path;
    use std::process::{ExitStatus, Output};

    use super::{PolicyInstallError, install_command, result_of, staged_policy};

    const PACKAGED_POLICY: &str =
        include_str!("../../../../packaging/linux/dev.wsquarepa.Adamantine.policy");

    fn exited(code: i32, stderr: &str) -> io::Result<Output> {
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    #[test]
    fn the_staged_file_is_the_packaged_policy() {
        let staged = staged_policy().expect("the policy is staged");

        let written = std::fs::read_to_string(staged.path()).expect("the staged file reads");
        assert_eq!(written, PACKAGED_POLICY);
    }

    #[test]
    fn pkexec_installs_the_staged_file_into_the_system_polkit_actions_directory() {
        let command = install_command(Path::new("/tmp/staged.policy"));

        assert_eq!(command.get_program(), "pkexec");
        let arguments: Vec<&OsStr> = command.get_args().collect();
        assert_eq!(
            arguments,
            [
                "/usr/bin/install",
                "-m",
                "644",
                "/tmp/staged.policy",
                "/usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy",
            ]
        );
    }

    #[test]
    fn a_pkexec_that_exits_zero_installed_the_file() {
        assert!(result_of(exited(0, "")).is_ok());
    }

    #[test]
    fn a_failed_pkexec_reports_its_exit_status_and_stderr() {
        let error = result_of(exited(
            126,
            "Error executing command as another user: Request dismissed\n",
        ))
        .expect_err("pkexec failed");

        assert_eq!(
            error.to_string(),
            "pkexec exited with status 126: Error executing command as another user: Request \
             dismissed"
        );
    }

    #[test]
    fn no_pkexec_on_path_is_its_own_case() {
        let error = result_of(Err(io::Error::from(io::ErrorKind::NotFound)))
            .expect_err("pkexec did not start");

        assert!(matches!(error, PolicyInstallError::NoPkexec), "{error:?}");
    }
}
