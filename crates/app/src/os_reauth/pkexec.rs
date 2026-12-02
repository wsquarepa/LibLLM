//! The Linux [`PolicyInstaller`]: `pkexec` copies the embedded policy file into the system
//! polkit actions directory as root.

use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{self, Path};
use std::process::{Command, Output};

use tempfile::NamedTempFile;

use super::policy_install::{PolicyInstallError, PolicyInstaller};
use super::polkit::POLICY;

const PKEXEC: &str = "pkexec";
/// An absolute path, because `pkexec` resolves a bare program name through the caller's `PATH`
/// and would run as root whatever `install` comes first there.
const INSTALL: &str = "/usr/bin/install";
const DESTINATION: &str = "/usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy";

/// Writes the embedded policy file to a private temporary file in `directory`, which `pkexec`
/// then copies as root. The file's path is absolute even when `directory` is relative (a
/// relative `$TMPDIR`), because `pkexec` runs `install` from another working directory.
fn staged_policy(directory: &Path) -> io::Result<NamedTempFile> {
    let mut staged = tempfile::Builder::new()
        .prefix("dev.wsquarepa.Adamantine.")
        .suffix(".policy")
        .tempfile_in(path::absolute(directory)?)?;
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

/// The search path glibc's `execvp` uses when `PATH` is unset (`confstr(_CS_PATH)`), which is
/// where spawning a bare `pkexec` then looks.
const DEFAULT_SEARCH_PATH: &str = "/bin:/usr/bin";

/// The directories a bare program name is looked up in: `path`, the value of `PATH`, or the
/// default search path when it is unset.
fn search_path(path: Option<OsString>) -> OsString {
    path.unwrap_or_else(|| OsString::from(DEFAULT_SEARCH_PATH))
}

/// Any of the owner, group or other execute bits.
const EXECUTABLE_BITS: u32 = 0o111;

/// Whether a directory of `search_path`, a `PATH` value, holds an executable file named
/// `program`, as the lookup `Command` makes for a bare program name would find it.
fn on_path(search_path: &OsStr, program: &str) -> bool {
    env::split_paths(search_path).any(|directory| {
        directory.join(program).metadata().is_ok_and(|metadata| {
            metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_BITS != 0
        })
    })
}

/// What running `pkexec` came to. A `pkexec` that could not be found is not on `PATH`.
fn result_of(ran: io::Result<Output>) -> Result<(), PolicyInstallError> {
    let output = ran.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => PolicyInstallError::NoPkexec,
        _ => PolicyInstallError::Spawn(error),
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
    fn can_run(&self) -> bool {
        on_path(&search_path(env::var_os("PATH")), PKEXEC)
    }

    fn install(&self) -> Result<(), PolicyInstallError> {
        let staged = staged_policy(&env::temp_dir()).map_err(PolicyInstallError::Stage)?;
        result_of(install_command(staged.path()).output())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::{Component, Path, PathBuf};
    use std::process::{ExitStatus, Output};

    use super::super::polkit::POLICY;
    use super::{
        DEFAULT_SEARCH_PATH, PolicyInstallError, install_command, on_path, result_of, search_path,
        staged_policy,
    };

    fn exited(code: i32, stderr: &str) -> io::Result<Output> {
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    /// `target` as a path relative to the working directory.
    fn relative_to_working_directory(target: &Path) -> PathBuf {
        let working = std::env::current_dir().expect("the working directory is known");
        let mut relative: PathBuf = working
            .components()
            .skip(1)
            .map(|_| Component::ParentDir)
            .collect();
        relative.push(target.strip_prefix("/").expect("the target is absolute"));
        relative
    }

    #[test]
    fn a_relative_temporary_directory_still_stages_the_policy_at_an_absolute_path() {
        let directory = tempfile::tempdir().expect("a directory is made");
        let relative = relative_to_working_directory(directory.path());
        assert!(relative.is_relative());

        let staged = staged_policy(&relative).expect("the policy is staged");

        assert!(staged.path().is_absolute(), "{}", staged.path().display());
        let written = fs::read_to_string(staged.path()).expect("the staged file reads");
        assert_eq!(written, POLICY);
    }

    #[test]
    fn an_unset_path_searches_the_default_directories_as_spawning_does() {
        assert_eq!(search_path(None), DEFAULT_SEARCH_PATH);
        assert_eq!(search_path(Some(OsString::from("/opt/bin"))), "/opt/bin");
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

    /// A `PATH` value of an empty directory and one holding `pkexec` with `mode`.
    fn search_path_with_pkexec(mode: u32) -> (tempfile::TempDir, tempfile::TempDir, OsString) {
        let empty = tempfile::tempdir().expect("a directory is made");
        let holding = tempfile::tempdir().expect("a directory is made");
        let pkexec = holding.path().join("pkexec");
        fs::write(&pkexec, "").expect("the file is written");
        fs::set_permissions(&pkexec, fs::Permissions::from_mode(mode)).expect("the mode is set");
        let search_path =
            std::env::join_paths([empty.path(), holding.path()]).expect("the paths join");
        (empty, holding, search_path)
    }

    #[test]
    fn an_executable_pkexec_in_any_directory_of_the_path_is_found() {
        let (_empty, _holding, search_path) = search_path_with_pkexec(0o755);

        assert!(on_path(&search_path, "pkexec"));
    }

    #[test]
    fn a_pkexec_that_is_not_executable_or_not_there_is_not_found() {
        let (_empty, _holding, search_path) = search_path_with_pkexec(0o644);

        assert!(!on_path(&search_path, "pkexec"));
        assert!(!on_path(&search_path, "pkttyagent"));
        assert!(!on_path(OsStr::new(""), "pkexec"));
    }
}
