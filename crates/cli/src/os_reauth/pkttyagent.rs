//! polkit's text agent, `pkttyagent`, started beside the OS check so that a terminal or SSH
//! login can answer it. pkttyagent registers in fallback mode for this process only, so a desktop
//! session's own agent still answers when there is one.

use std::fs;
use std::io::{self, Read};
use std::process::{self, Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::Arc;

use adamantine_app::os_reauth::{Availability, OsAuthenticator, OsReauthError};
use adamantine_core::text::error_chain;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use thiserror::Error;

const PROGRAM: &str = "pkttyagent";
const STAT_PATH: &str = "/proc/self/stat";
/// The descriptor pkttyagent closes once its agent is registered. Without `unsafe` code a child
/// can be handed a descriptor only as its stdin, stdout or stderr, so the notification pipe is its
/// stdout; pkttyagent prompts on the controlling terminal, never on stdout.
const NOTIFY_FD: &str = "1";
/// The 1-based field of `/proc/<pid>/stat` holding the start time polkit identifies a process by.
const START_TIME_FIELD: usize = 22;
/// The 1-based field of `/proc/<pid>/stat` that follows the parenthesised command name.
const FIRST_FIELD_AFTER_NAME: usize = 3;

/// Why pkttyagent was not started or not ready. The check runs anyway: a desktop agent may still
/// answer it, and if none does, polkit's answer is reported as unavailable.
#[derive(Debug, Error)]
enum TextAgentError {
    #[error("cannot read the start time of this process from {STAT_PATH}")]
    ReadStat(#[source] io::Error),
    #[error("{STAT_PATH} has no start time in field {START_TIME_FIELD}: {stat:?}")]
    MalformedStat { stat: String },
    #[error("cannot create the pipe {PROGRAM} reports readiness on")]
    Pipe(#[source] io::Error),
    #[error(
        "cannot start {PROGRAM}; install polkit's {PROGRAM} to get a text prompt in a terminal"
    )]
    Spawn(#[source] io::Error),
    #[error("cannot read the readiness notification of {PROGRAM}")]
    Notify(#[source] io::Error),
    #[error("cannot tell whether {PROGRAM} is still running")]
    Poll(#[source] io::Error),
    #[error("cannot wait for {PROGRAM} to exit")]
    Wait(#[source] io::Error),
    #[error("{PROGRAM} exited before it was ready ({status}); cannot read what it wrote on stderr")]
    Stderr {
        status: ExitStatus,
        #[source]
        source: io::Error,
    },
    #[error(
        "{PROGRAM} exited before it was ready ({status}){}",
        stderr_suffix(stderr)
    )]
    Exited { status: ExitStatus, stderr: String },
}

/// What a pkttyagent that exited wrote on stderr, as a suffix to its error, or nothing when it
/// wrote nothing.
fn stderr_suffix(stderr: &str) -> String {
    if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    }
}

/// The platform's check with pkttyagent running for its duration.
#[derive(Debug)]
pub(super) struct WithTextAgent(pub(super) Arc<dyn OsAuthenticator>);

impl OsAuthenticator for WithTextAgent {
    fn mechanism(&self) -> &'static str {
        self.0.mechanism()
    }

    fn availability(&self) -> Availability {
        self.0.availability()
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        let agent = text_agent_command()
            .and_then(TextAgent::start)
            .inspect_err(|error| {
                tracing::warn!(
                    program = PROGRAM,
                    error = error_chain(error).as_str(),
                    "os_reauth.text_agent"
                );
            })
            .ok();
        let outcome = self.0.authenticate();
        drop(agent);
        outcome
    }
}

/// A registered pkttyagent, terminated and reaped when dropped.
struct TextAgent {
    child: Child,
}

/// The pkttyagent command that registers an agent for this process.
fn text_agent_command() -> Result<Command, TextAgentError> {
    let stat = fs::read_to_string(STAT_PATH).map_err(TextAgentError::ReadStat)?;
    let start_time = start_time(&stat).ok_or(TextAgentError::MalformedStat { stat })?;
    let mut command = Command::new(PROGRAM);
    command.args(arguments(process::id(), start_time));
    Ok(command)
}

impl TextAgent {
    /// Starts `command`, pkttyagent for this process, and waits until its agent is registered, which is when
    /// it closes [`NOTIFY_FD`]. The wait ends too if it exits, as it does without a controlling
    /// terminal or polkit authority, and is bounded by its single D-Bus registration call.
    ///
    /// A registered agent keeps running with its stderr open, while an exiting one closes every
    /// descriptor, so a hung-up stderr tells the two apart even before the exiting agent can be
    /// reaped. Its exit is then waited for. An exit closes the notify pipe and stderr one after
    /// the other, so a check landing between the two still takes the agent as ready; that loses
    /// only its log entry, because the check then runs without it as it would after a failed
    /// start.
    fn start(mut command: Command) -> Result<Self, TextAgentError> {
        let (mut notifications, notifier) = io::pipe().map_err(TextAgentError::Pipe)?;
        let child = command
            .stdin(Stdio::inherit())
            .stdout(notifier)
            // pkttyagent prompts on the controlling terminal and writes to stderr when it fails
            // to start, so piping it keeps that failure out of the user's terminal and in the
            // log, beside admc's own line for the outcome. Once it is ready, the
            // polkit-agent-helper-1 it spawns for each prompt inherits this stderr and writes a
            // line per attempt into the pipe, which nothing reads; that output is a few lines, far
            // below the pipe's capacity, so it never blocks the helper.
            .stderr(Stdio::piped())
            .spawn()
            .map_err(TextAgentError::Spawn)?;
        // The command holds the write end, so the read below sees end-of-file only once both
        // its copy and pkttyagent's are closed.
        drop(command);
        let mut agent = Self { child };
        notifications
            .read_to_end(&mut Vec::new())
            .map_err(TextAgentError::Notify)?;
        let Some(stderr) = agent.child.stderr.as_ref() else {
            return Ok(agent);
        };
        if !hung_up(stderr).map_err(TextAgentError::Poll)? {
            return Ok(agent);
        }
        let status = agent.child.wait().map_err(TextAgentError::Wait)?;
        let mut written = Vec::new();
        if let Some(mut stderr) = agent.child.stderr.take() {
            stderr
                .read_to_end(&mut written)
                .map_err(|source| TextAgentError::Stderr { status, source })?;
        }
        Err(exited(status, &written))
    }
}

/// Whether every writer of `stderr` has closed it, found without waiting.
fn hung_up(stderr: &ChildStderr) -> io::Result<bool> {
    let mut polled = [PollFd::new(stderr, PollFlags::IN)];
    poll(&mut polled, Some(&Timespec::default()))?;
    Ok(polled[0].revents().contains(PollFlags::HUP))
}

/// The error of a pkttyagent that exited with `status` before it was ready, keeping what it wrote
/// on stderr so the reason reaches the log instead of the user's terminal.
fn exited(status: ExitStatus, stderr: &[u8]) -> TextAgentError {
    TextAgentError::Exited {
        status,
        stderr: String::from_utf8_lossy(stderr).trim().to_owned(),
    }
}

impl Drop for TextAgent {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill().and_then(|()| self.child.wait()) {
            tracing::warn!(
                program = PROGRAM,
                error = error_chain(&error).as_str(),
                "os_reauth.text_agent.stop"
            );
        }
    }
}

/// The start time in field 22 of a `/proc/<pid>/stat` line, in clock ticks after boot, or `None`
/// when the line has none. The command name in field 2 is in parentheses and may itself hold
/// spaces and parentheses, so fields are counted after its last `)`.
fn start_time(stat: &str) -> Option<u64> {
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name
        .split_whitespace()
        .nth(START_TIME_FIELD - FIRST_FIELD_AFTER_NAME)?
        .parse()
        .ok()
}

/// The arguments registering pkttyagent as a fallback agent for the process `pid` that started
/// at `start_time`, notifying readiness on [`NOTIFY_FD`].
fn arguments(pid: u32, start_time: u64) -> [String; 5] {
    [
        "--process".to_owned(),
        format!("{pid},{start_time}"),
        "--fallback".to_owned(),
        "--notify-fd".to_owned(),
        NOTIFY_FD.to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;

    use super::*;

    /// A real `/proc/<pid>/stat` line, whose 22nd field is `538274`.
    const STAT: &str = "2090047 (cat) R 2090045 2090045 2090045 0 -1 4194304 135 0 1 0 0 0 0 0 \
        16 -4 1 0 538274 6688768 556 18446744073709551615 94063599611904 94063599652273 0 0 0 0";

    #[test]
    fn the_start_time_is_the_twenty_second_field() {
        assert_eq!(start_time(STAT), Some(538_274));
    }

    #[test]
    fn a_command_name_with_spaces_and_parentheses_does_not_shift_the_fields() {
        let stat = STAT.replace("(cat)", "(a) b (c))");

        assert_eq!(start_time(&stat), Some(538_274));
    }

    #[test]
    fn a_stat_line_without_a_start_time_has_none() {
        assert_eq!(start_time("2090047 (cat) R 2090045"), None);
        assert_eq!(start_time("2090047 cat R"), None);
        assert_eq!(start_time(&STAT.replace("538274", "soon")), None);
    }

    #[test]
    fn an_agent_that_exits_early_is_reported_with_what_it_wrote_on_stderr() {
        let error = exited(
            ExitStatus::from_raw(1 << 8),
            b"Authorization not available. Check if polkit service is running.\n",
        );

        assert_eq!(
            error.to_string(),
            "pkttyagent exited before it was ready (exit status: 1): \
             Authorization not available. Check if polkit service is running."
        );
    }

    #[test]
    fn an_agent_that_exits_early_without_a_word_on_stderr_is_reported_by_its_status_alone() {
        let error = exited(ExitStatus::from_raw(1 << 8), b"\n");

        assert_eq!(
            error.to_string(),
            "pkttyagent exited before it was ready (exit status: 1)"
        );
    }

    #[test]
    fn an_unreadable_stderr_still_reports_the_exit_status() {
        let error = TextAgentError::Stderr {
            status: ExitStatus::from_raw(1 << 8),
            source: io::Error::other("broken pipe"),
        };

        assert_eq!(
            error.to_string(),
            "pkttyagent exited before it was ready (exit status: 1); cannot read what it wrote \
             on stderr"
        );
    }

    /// A shell running `script` in place of pkttyagent.
    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn is_running(pid: u32) -> bool {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }

    #[test]
    fn an_agent_that_closes_its_notify_pipe_and_runs_on_is_ready_until_dropped() {
        let agent = TextAgent::start(shell("exec >&-; exec sleep 60")).expect("the agent is ready");
        let pid = agent.child.id();
        assert!(is_running(pid));

        drop(agent);

        assert!(!is_running(pid), "the agent is killed and reaped");
    }

    #[test]
    fn an_agent_that_exits_without_a_word_is_reported_by_its_status() {
        let error = TextAgent::start(Command::new("/bin/false"))
            .err()
            .expect("the agent exits before it is ready");

        assert!(
            matches!(&error, TextAgentError::Exited { status, stderr } if status.code() == Some(1) && stderr.is_empty()),
            "{error:?}"
        );
    }

    #[test]
    fn an_agent_that_exits_early_is_reported_with_its_status_and_stderr() {
        let error = TextAgent::start(shell("echo 'no polkit authority' >&2; exit 3"))
            .err()
            .expect("the agent exits before it is ready");

        assert_eq!(
            error.to_string(),
            "pkttyagent exited before it was ready (exit status: 3): no polkit authority"
        );
    }

    #[test]
    fn the_agent_registers_as_a_fallback_for_this_process_and_notifies_on_its_stdout() {
        assert_eq!(
            arguments(4242, 538_274),
            ["--process", "4242,538274", "--fallback", "--notify-fd", "1"]
        );
    }
}
