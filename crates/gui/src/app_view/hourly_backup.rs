//! The hourly backup while the directory is unlocked (ADR-0024). A timer asks the application
//! crate's schedule once a tick and runs the backup when it is due.

use std::time::{Duration, Instant};

use adamantine_app::backup_schedule::{
    self, HourlyBackupBlocker, HourlyBackupDecision, HourlyBackupState,
};
use adamantine_app::data_operation::DataOperation;
use adamantine_backup::snapshot::Snapshot;
use adamantine_core::text::error_chain;
use gpui::{Context, Task, Window};

use super::{AppView, feedback};

/// How often the timer asks whether the hourly backup is due. A blocked backup is tried again
/// one tick later.
const TICK: Duration = Duration::from_secs(60);

/// The running timer and when the last hourly attempt started.
pub(super) struct HourlyBackupTimer {
    last_attempt: Instant,
    _ticks: Task<()>,
}

impl AppView {
    /// Starts the hourly backup timer for the directory just unlocked, counting from now.
    pub(super) fn start_hourly_backups(&mut self, cx: &mut Context<Self>) {
        let ticks = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update(cx, |view, cx| view.hourly_backup_tick(cx));
                if ticked.is_err() {
                    break;
                }
            }
        });
        self.hourly_backup = Some(HourlyBackupTimer {
            last_attempt: cx.background_executor().now(),
            _ticks: ticks,
        });
    }

    /// Takes the hourly backup if it is due. A window that is closing takes its closing backup or
    /// goes without one, and the app would quit under a second one. If it stays open after all, the
    /// next tick makes up for this one.
    fn hourly_backup_tick(&mut self, cx: &mut Context<Self>) {
        if self.is_closing() {
            return;
        }
        let Some(timer) = &self.hourly_backup else {
            return;
        };
        let now = cx.background_executor().now();
        let state = HourlyBackupState {
            enabled: self.saved(cx).backup.enabled,
            since_last_attempt: now.saturating_duration_since(timer.last_attempt),
            reply_streaming: self.chat.read(cx).is_generating(),
            running: self.data_operations.running(),
            index_unavailable: self.backup_index_unavailable(),
        };
        match backup_schedule::decide_hourly_backup(&state) {
            HourlyBackupDecision::Off | HourlyBackupDecision::NotDue => {}
            HourlyBackupDecision::Blocked(blocker) => defer_hourly_backup(blocker),
            HourlyBackupDecision::Due => self.take_hourly_backup(now, cx),
        }
    }

    /// Takes the hourly backup off the foreground thread as a backup data operation, with the
    /// retention settings `config.toml` holds now. A failure is a toast with Details; either
    /// way the next attempt is an hour later.
    fn take_hourly_backup(&mut self, now: Instant, cx: &mut Context<Self>) {
        let (Some(directory), Some(timer)) = (
            self.session.directory().cloned(),
            self.hourly_backup.as_mut(),
        ) else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::Backup) {
            Ok(operation) => operation,
            Err(busy) => {
                defer_hourly_backup(HourlyBackupBlocker::DataOperation(busy.running));
                return;
            }
        };
        timer.last_attempt = now;
        self.back_up_in_background(
            (directory, self.keys().cloned()),
            operation,
            backup_schedule::take_hourly_backup,
            Self::finish_hourly_backup,
            cx,
        );
    }

    /// Lists a new point in the open Settings, with a warning toast when the last full backup cannot
    /// be read, or shows a failure toast. Whatever the outcome, redraws what waited for the operation
    /// to end.
    fn finish_hourly_backup(
        &mut self,
        outcome: anyhow::Result<Snapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(backup) => {
                tracing::info!(outcome = ?backup, "app_view.hourly_backup");
                if let Snapshot::Taken { base_unreadable } = backup {
                    self.load_backup_points(cx);
                    if base_unreadable {
                        feedback::warning(feedback::TAKEN_IN_FULL, window, cx);
                    }
                }
            }
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.hourly_backup");
                feedback::failure("The hourly backup failed", format!("{error:#}"), window, cx);
            }
        }
        cx.notify();
    }
}

/// Records that a due hourly backup waits for the next tick because of `blocker`.
fn defer_hourly_backup(blocker: HourlyBackupBlocker) {
    tracing::debug!(blocker = ?blocker, result = "deferred", "app_view.hourly_backup");
}
