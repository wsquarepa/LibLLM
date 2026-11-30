//! The hourly backup while the directory is unlocked (ADR-0024). A timer asks the application
//! crate's schedule once a tick and runs the backup when it is due.

use std::time::{Duration, Instant};

use adamantine_app::backup_schedule::{self, HourlyBackupDecision, HourlyBackupState, Snapshot};
use adamantine_app::data_operation::DataOperation;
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
    pub(super) fn start_hourly_backups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ticks = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update_in(cx, |view, window, cx| {
                    view.hourly_backup_tick(window, cx);
                });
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

    fn hourly_backup_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(timer) = &self.hourly_backup else {
            return;
        };
        let now = cx.background_executor().now();
        let state = HourlyBackupState {
            enabled: self.chat_config.backup.enabled,
            since_last_attempt: now.saturating_duration_since(timer.last_attempt),
            reply_streaming: self.chat.read(cx).is_generating(),
            running: self.data_operations.running(),
        };
        match backup_schedule::decide_hourly_backup(&state) {
            HourlyBackupDecision::Off | HourlyBackupDecision::NotDue => {}
            HourlyBackupDecision::Blocked(blocker) => {
                tracing::debug!(blocker = ?blocker, result = "deferred", "app_view.hourly_backup");
            }
            HourlyBackupDecision::Due => self.take_hourly_backup(now, window, cx),
        }
    }

    /// Takes the hourly backup off the foreground thread as a backup data operation, with the
    /// retention settings `config.toml` holds now. A failure is a toast with Details; either
    /// way the next attempt is an hour later.
    fn take_hourly_backup(&mut self, now: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(directory), Some(timer)) =
            (self.session.directory.clone(), self.hourly_backup.as_mut())
        else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::Backup) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::debug!(running = %busy.running, result = "deferred", "app_view.hourly_backup");
                return;
            }
        };
        timer.last_attempt = now;
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                drop(operation);
                self.finish_hourly_backup(Err(error.to_string()), window, cx);
                return;
            }
        };
        let keys = self.session.keys.clone();
        let work = cx.background_executor().spawn(async move {
            let outcome =
                backup_schedule::take_hourly_backup(directory.path(), keys.as_ref(), &backup);
            drop(operation);
            outcome.map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |view, window, cx| {
                view.finish_hourly_backup(outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Lists a new point in the open Settings, or shows a failure toast.
    fn finish_hourly_backup(
        &mut self,
        outcome: Result<Snapshot, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(backup) => {
                tracing::info!(outcome = ?backup, "app_view.hourly_backup");
                if backup == Snapshot::Taken {
                    self.load_backup_points(cx);
                }
            }
            Err(error) => {
                tracing::error!(error = %error, "app_view.hourly_backup");
                feedback::failure("The hourly backup failed", error, window, cx);
            }
        }
    }
}
