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
