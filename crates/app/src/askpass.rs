//! Obtaining a passkey from an external program, so a password manager can supply it.
//!
//! The program named by [`ASKPASS_ENV`] is run with no arguments and no stdin; the prompt to show
//! the user is in [`PROMPT_ENV`]. What it prints to stdout is the passkey.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use thiserror::Error;
use zeroize::Zeroizing;

/// Names the executable that prints the passkey.
pub const ASKPASS_ENV: &str = "ADAMANTINE_ASKPASS";

/// Carries the prompt text to the askpass program.
pub const PROMPT_ENV: &str = "ADAMANTINE_ASKPASS_PROMPT";

pub const PASSKEY_PROMPT: &str = "Adamantine Chat passkey";
pub const ARCHIVED_PASSKEY_PROMPT: &str = "Adamantine Chat archived passkey";

/// The longest stderr, in characters, that an error carries.
const STDERR_LIMIT: usize = 400;

#[derive(Debug, Error)]
pub enum AskpassError {
    #[error("{} could not be run: {source}", .program.display())]
    Spawn {
        program: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} failed ({status}){}", .program.display(), stderr_suffix(.stderr))]
    Failed {
        program: PathBuf,
        status: ExitStatus,
        stderr: String,
    },
    #[error("{} printed an empty passkey ({status}){}", .program.display(), stderr_suffix(.stderr))]
    Empty {
        program: PathBuf,
        status: ExitStatus,
        stderr: String,
    },
    #[error("{} printed output that is not valid UTF-8 ({status}){}", .program.display(), stderr_suffix(.stderr))]
    NotUtf8 {
        program: PathBuf,
        status: ExitStatus,
        stderr: String,
    },
}

fn stderr_suffix(stderr: &str) -> String {
    if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    }
}

/// The askpass program named by [`ASKPASS_ENV`] in `value`, which is the variable's value as
/// read once at start-up. An empty value counts as unset.
pub fn program_from_value(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Reads [`ASKPASS_ENV`] from the process environment.
pub fn program_from_env() -> Option<PathBuf> {
    program_from_value(std::env::var_os(ASKPASS_ENV))
}

/// Runs `program` with `prompt` in [`PROMPT_ENV`] and returns what it printed to stdout minus
/// one trailing `\n` (and a `\r` before it). Everything else, spaces included, is the passkey.
///
/// Blocks until the program exits, so call it off the UI thread. Errors with
/// [`AskpassError::Spawn`] when it cannot be started, [`AskpassError::Failed`] for a non-zero
/// exit, [`AskpassError::NotUtf8`] for output that is not UTF-8, and [`AskpassError::Empty`]
/// when nothing is left after the line ending is removed. The last three carry the exit status
/// and a trimmed, truncated copy of stderr.
pub fn run_askpass(program: &Path, prompt: &str) -> Result<Zeroizing<String>, AskpassError> {
    let output = Command::new(program)
        .env(PROMPT_ENV, prompt)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| AskpassError::Spawn {
            program: program.to_path_buf(),
            source,
        })?;
    // Pipe reads may have grown the buffer by reallocation, leaving earlier copies of a partial
    // read behind unzeroed; only the final buffer is wiped.
    let stdout = Zeroizing::new(output.stdout);
    let status = output.status;
    let stderr = summarize_stderr(&output.stderr);
    if !status.success() {
        return Err(AskpassError::Failed {
            program: program.to_path_buf(),
            status,
            stderr,
        });
    }
    let Ok(text) = std::str::from_utf8(&stdout) else {
        return Err(AskpassError::NotUtf8 {
            program: program.to_path_buf(),
            status,
            stderr,
        });
    };
    let passkey = strip_one_line_ending(text);
    if passkey.is_empty() {
        return Err(AskpassError::Empty {
            program: program.to_path_buf(),
            status,
            stderr,
        });
    }
    Ok(Zeroizing::new(passkey.to_owned()))
}

fn strip_one_line_ending(text: &str) -> &str {
    match text.strip_suffix('\n') {
        Some(line) => line.strip_suffix('\r').unwrap_or(line),
        None => text,
    }
}

fn summarize_stderr(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let trimmed = text.trim();
    match trimmed.char_indices().nth(STDERR_LIMIT) {
        Some((cut, _)) => format!("{}...", &trimmed[..cut]),
        None => trimmed.to_owned(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::{AskpassError, PROMPT_ENV, run_askpass};

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn passkey_of(body: &str) -> Result<String, AskpassError> {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "askpass", body);
        run_askpass(&program, "Passkey").map(|passkey| passkey.as_str().to_owned())
    }

    #[test]
    fn one_trailing_newline_is_removed() {
        assert_eq!(passkey_of("printf 'hunter2\\n'").unwrap(), "hunter2");
    }

    #[test]
    fn output_without_a_trailing_newline_is_kept_whole() {
        assert_eq!(passkey_of("printf 'hunter2'").unwrap(), "hunter2");
    }

    #[test]
    fn a_crlf_ending_is_removed_as_one_line_ending() {
        assert_eq!(passkey_of("printf 'hunter2\\r\\n'").unwrap(), "hunter2");
    }

    #[test]
    fn only_one_line_ending_is_removed_and_spaces_are_kept() {
        assert_eq!(
            passkey_of("printf '  pass phrase \\n\\n'").unwrap(),
            "  pass phrase \n"
        );
    }

    #[test]
    fn a_bare_carriage_return_is_part_of_the_passkey() {
        assert_eq!(passkey_of("printf 'hunter2\\r'").unwrap(), "hunter2\r");
    }

    #[test]
    fn the_prompt_arrives_in_the_environment_with_no_arguments_and_no_stdin() {
        let passkey = passkey_of(
            "[ \"$#\" -eq 0 ] || exit 3\n\
             [ -z \"$(cat)\" ] || exit 4\n\
             printf '%s' \"$ADAMANTINE_ASKPASS_PROMPT\"",
        )
        .unwrap();
        assert_eq!(passkey, "Passkey");
        assert_eq!(PROMPT_ENV, "ADAMANTINE_ASKPASS_PROMPT");
    }

    #[test]
    fn a_non_zero_exit_reports_the_status_and_stderr() {
        let error = passkey_of("echo 'vault is locked' >&2\nprintf 'ignored'\nexit 7").unwrap_err();
        let AskpassError::Failed { status, stderr, .. } = &error else {
            panic!("expected Failed, got {error:?}");
        };
        assert_eq!(status.code(), Some(7));
        assert_eq!(stderr, "vault is locked");
        let message = error.to_string();
        assert!(message.contains("askpass"), "{message}");
        assert!(message.contains("exit status: 7"), "{message}");
        assert!(message.contains("vault is locked"), "{message}");
    }

    #[test]
    fn long_stderr_is_truncated_in_the_message() {
        let error = passkey_of("head -c 5000 /dev/zero | tr '\\0' x >&2\nexit 1").unwrap_err();
        let message = error.to_string();
        assert!(message.len() < 1000, "{} bytes", message.len());
    }

    #[test]
    fn empty_output_is_an_error_carrying_the_status_and_stderr() {
        let error = passkey_of("echo 'nothing found' >&2").unwrap_err();
        let AskpassError::Empty { status, stderr, .. } = &error else {
            panic!("expected Empty, got {error:?}");
        };
        assert!(status.success());
        assert_eq!(stderr, "nothing found");
        assert!(error.to_string().contains("nothing found"));
    }

    #[test]
    fn output_that_is_only_a_line_ending_is_empty() {
        assert!(matches!(
            passkey_of("printf '\\r\\n'"),
            Err(AskpassError::Empty { .. })
        ));
        assert!(matches!(
            passkey_of("printf '\\n'"),
            Err(AskpassError::Empty { .. })
        ));
    }

    #[test]
    fn output_that_is_not_utf8_is_an_error_not_lossy() {
        assert!(matches!(
            passkey_of("printf '\\377\\376'"),
            Err(AskpassError::NotUtf8 { .. })
        ));
    }

    #[test]
    fn a_missing_program_is_a_spawn_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("no-such-program");
        let error = run_askpass(&missing, "Passkey").unwrap_err();
        assert!(matches!(error, AskpassError::Spawn { .. }), "{error:?}");
        assert!(error.to_string().contains("no-such-program"));
    }
}
