//! Restore… of Settings › Data & security (ADR-0024).
//!
//! The confirmation names the backup point and asks, for an archived chain, for the passkey it
//! was made with, which is checked off the foreground before anything changes. The restore then
//! runs as the restore data operation with the database lent to its worker (see
//! [`AppView::lend_database`]). When the lost data guard refuses, a second confirmation names
//! what would be discarded, and accepting it restores again. The archived keys are held only
//! until that question is answered; they are never stored, remembered or written to config.

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::backup_restore::{
    BackupError, NewerDataLoss, PredatedRows, RestoreError, restore_backup,
};
use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{App, Context, Window};
use gpui_component::notification::NotificationType as Level;

use super::AppView;
use super::row_operation::RowReport;
use crate::confirm::{self, Reported, Weight};
use crate::settings_modal::Row;

const RESTORE_PROGRESS: &str =
    "Restoring the backup point… The window takes input again when it is done.";
const STREAMING_NOTE: &str = "Wait for the reply to finish before restoring a backup point.";
const RESTORED: &str = "The backup point is restored. The replaced data is kept as a safety copy.";
const RESTORED_WITH_WARNING: &str = "The backup was restored with a warning";
const NOT_RUN: &str = "The restore did not run";
const DISCARD_TITLE: &str = "Discard newer data";
const DISCARD_VERB: &str = "Restore and discard";
const SAFETY_COPY_NOTE: &str = "Your current data is kept as a safety copy until the next restore.";
const RESTORE_TITLE: &str = "Restore backup point";
const RESTORE_VERB: &str = "Restore";
const PASSKEY_NOTE: &str = "Enter the passkey this backup was made with. It is used for this \
                            restore only and is not kept.";

/// A restore the lost data guard refused, while the question about discarding is open.
pub(super) struct PendingDiscard {
    point_id: String,
    /// The keys of an archived chain, dropped once the question is answered.
    archived: Option<KeySet>,
}

/// What a restore's worker hands back: the point, the archived keys it was given, and how the
/// restore went.
type Restored = (String, Option<KeySet>, Result<(), RestoreError>);

/// What the question says about restoring the point `taken` then.
fn consequence(taken: &str) -> String {
    format!(
        "Restore your data from {taken}? Your current data is replaced and kept as a safety copy until \
         the next restore."
    )
}

/// What could not be done, for the file step the backup crate calls `action`, in words that its
/// cause can follow. A step this does not know reads as a file that could not be read or written.
fn failed_step(action: &str) -> &'static str {
    match action {
        "failed to read the backup file"
        | "failed to open file for hashing:"
        | "failed to read file for hashing:" => "a backup file could not be read",
        "rewrite" | "rewrite the backup file" => "a backup file could not be rewritten",
        "read" => "a file of the backups could not be read",
        "remove" => "a file of the backups could not be removed",
        "failed to write index file" => "the list of backup points could not be written",
        "atomic write of rekey journal" => "the record of a passkey change could not be written",
        "look for the database" => "the database could not be looked for",
        "failed to write the restored database to" => "the restored database could not be written",
        "failed to put the restored database in place at" => {
            "the restored database could not be put in place"
        }
        "failed to remove a file of the old database," => {
            "a file of the old database could not be removed"
        }
        "failed to create pre_restore directory" => {
            "the folder for the safety copy could not be created"
        }
        "stage pre-restore safety backup at"
        | "stage pre-restore safety WAL from"
        | "commit pre-restore safety WAL to"
        | "commit pre-restore safety backup to" => "the safety copy of your data could not be made",
        "remove the earlier safety copy file" => "an earlier safety copy could not be removed",
        "list the safety copies in" => "the safety copies could not be listed",
        "flush to disk:" => "a change could not be flushed to disk",
        _ => "a file could not be read or written",
    }
}

/// What went wrong, without the path that the error's own text leads with, or `None` for an error
/// whose text says it first.
fn plain_reason(error: &RestoreError) -> Option<String> {
    let RestoreError::Backup(error) = error else {
        return None;
    };
    match error {
        BackupError::DamagedFile { .. } => Some("a backup file is damaged".to_owned()),
        BackupError::Io { action, source, .. } => {
            Some(format!("{}: {source}", failed_step(action)))
        }
        BackupError::Write { action, source, .. } => {
            // The write's own error names a path again; what the system said is below it.
            let cause = std::error::Error::source(source)
                .map_or_else(|| source.to_string(), ToString::to_string);
            Some(format!("{}: {cause}", failed_step(action)))
        }
        BackupError::IndexRead { .. } | BackupError::IndexParse { .. } => {
            Some("the list of backup points could not be read".to_owned())
        }
        BackupError::SaltMissing { .. } => Some("the salt file is missing".to_owned()),
        _ => None,
    }
}

/// What to say of a restore that ended in `error`: that it did not run, or that it ran and then
/// could not be made safe on disk, which is a warning. A reason whose first line is not the whole
/// error has the whole below it.
fn report_of(error: &RestoreError) -> RowReport {
    let chain = error_chain(error);
    let reason = match plain_reason(error) {
        Some(plain) => format!("{plain}\n{chain}"),
        None => chain,
    };
    if error.is_restored() {
        RowReport::Reported {
            level: Level::Warning,
            title: RESTORED_WITH_WARNING,
            report: format!("{RESTORED_WITH_WARNING}: {reason}"),
        }
    } else {
        RowReport::Failed {
            title: NOT_RUN,
            reason,
        }
    }
}

/// The second confirmation's text for the tables the guard counted rows in.
fn discarded_rows(predated: &[PredatedRows]) -> String {
    let counted: Vec<String> = predated
        .iter()
        .filter(|rows| rows.count > 0)
        .map(|rows| format!("{}: {}", rows.label, rows.count))
        .collect();
    format!(
        "This backup point predates data you have now, and restoring it discards that data \
         ({}). {SAFETY_COPY_NOTE}",
        counted.join(", ")
    )
}

/// The second confirmation's text when the live database could not be read to count rows.
fn unreadable_rows(labels: &[&str], reason: &str) -> String {
    format!(
        "This backup point predates the {} in your data, and the current database could not be \
         read to count them ({reason}). Restoring it discards them. {SAFETY_COPY_NOTE}",
        labels.join(", ")
    )
}

impl AppView {
    /// Says why a restore did not start, beside the backup points.
    fn report_not_run(&self, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        let report = RowReport::Failed {
            title: NOT_RUN,
            reason,
        };
        self.finish_row_operation(Row::BackupPoints, report, window, cx);
    }

    /// Asks whether to restore `point`, over Settings, or says inline why it cannot be restored
    /// now.
    pub(super) fn ask_to_restore(
        &self,
        point: BackupPoint,
        taken: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(note) = self.loan_refusal(STREAMING_NOTE, cx) {
            self.report_not_run(note, window, cx);
            return;
        }
        let this = cx.weak_entity();
        let body = consequence(taken);
        let is_archived = point.key_status.is_archived();
        let confirmed = move |question: Reported, window: &mut Window, cx: &mut App| {
            this.update(cx, |view, cx| {
                view.restore_confirmed(question, &point, window, cx)
            })
            .ok();
        };
        if is_archived {
            let body = format!("{body}\n\n{PASSKEY_NOTE}");
            let weight = Weight::Destroys;
            confirm::with_passkey(
                RESTORE_TITLE,
                body,
                RESTORE_VERB,
                weight,
                window,
                cx,
                confirmed,
            );
        } else {
            confirm::destructive_reported(RESTORE_TITLE, body, RESTORE_VERB, window, cx, confirmed);
        }
    }

    /// Restores `point` and closes `question`, which instead says why when the restore cannot
    /// start. The typed passkey of an archived chain is checked before anything changes.
    fn restore_confirmed(
        &mut self,
        question: Reported,
        point: &BackupPoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operation = match self.begin_loan(DataOperation::Restore, STREAMING_NOTE, cx) {
            Ok(operation) => operation,
            Err(note) => {
                question.refuse(note, window, cx);
                return;
            }
        };
        let point_id = point.id.clone();
        let refuse = NewerDataLoss::Refuse;
        if !point.key_status.is_archived() {
            question.finish(window, cx);
            self.start_restore(operation, point_id, None, refuse, window, cx);
            return;
        }
        self.check_passkey(
            question.clone(),
            point_id.clone(),
            operation,
            move |view, operation, archived, window, cx| {
                question.finish(window, cx);
                view.start_restore(operation, point_id, Some(archived), refuse, window, cx);
            },
            window,
            cx,
        );
    }

    fn start_restore(
        &mut self,
        operation: DataOperationGuard,
        point_id: String,
        archived: Option<KeySet>,
        newer_data_loss: NewerDataLoss,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_row(Row::BackupPoints, cx);
        self.lend_database(
            operation,
            RESTORE_PROGRESS,
            move |path, keys| {
                let outcome =
                    restore_backup(path, &point_id, keys, archived.as_ref(), newer_data_loss);
                (point_id, archived, outcome)
            },
            Self::finish_restore,
            window,
            cx,
        );
    }

    /// Says how the restore went, or asks whether to discard what the guard counted.
    fn finish_restore(
        &mut self,
        (point_id, archived, outcome): Restored,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let question = match outcome {
            Ok(()) => {
                tracing::info!(point_id = %point_id, result = "restored", "app_view.restore");
                let report = RowReport::Said(RESTORED.to_owned());
                self.finish_row_operation(Row::BackupPoints, report, window, cx);
                return;
            }
            Err(RestoreError::WouldDiscardNewerData { predated }) => discarded_rows(&predated),
            Err(RestoreError::LiveDataUnreadable { labels, source }) => {
                unreadable_rows(&labels, &error_chain(&source))
            }
            Err(error) => {
                tracing::error!(point_id = %point_id, error = %error_chain(&error), "app_view.restore");
                let report = report_of(&error);
                self.finish_row_operation(Row::BackupPoints, report, window, cx);
                return;
            }
        };
        tracing::info!(point_id = %point_id, result = "would_discard", "app_view.restore");
        if self.is_backing_up_to_close() {
            // The window is closing; the archived keys drop with the outcome.
            return;
        }
        self.pending_discard = Some(PendingDiscard { point_id, archived });
        let accepted = cx.weak_entity();
        let cancelled = accepted.clone();
        confirm::destructive_or_cancelled(
            DISCARD_TITLE,
            question,
            DISCARD_VERB,
            window,
            cx,
            move |window, cx| {
                accepted
                    .update(cx, |view, cx| view.restore_discarding(window, cx))
                    .ok();
            },
            move |_, cx| {
                cancelled
                    .update(cx, |view, _| view.pending_discard = None)
                    .ok();
            },
        );
    }

    /// Restores the point the guard refused, discarding the newer data it counted.
    fn restore_discarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PendingDiscard { point_id, archived }) = self.pending_discard.take() else {
            return;
        };
        let operation = match self.begin_loan(DataOperation::Restore, STREAMING_NOTE, cx) {
            Ok(operation) => operation,
            Err(note) => {
                self.report_not_run(note, window, cx);
                return;
            }
        };
        self.start_restore(
            operation,
            point_id,
            archived,
            NewerDataLoss::Accept,
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use adamantine_backup::error::BackupError;
    use adamantine_core::crypto::CryptoError;

    use super::*;

    #[test]
    fn a_failed_file_step_reads_as_a_sentence_before_its_cause() {
        let cause = || std::io::Error::other("no space");
        let io = |action| BackupError::Io {
            action,
            path: "/data".into(),
            source: cause(),
        };
        let write = BackupError::Write {
            action: "failed to write index file",
            path: "/data".into(),
            source: CryptoError::AtomicRename {
                path: "/data".into(),
                source: cause(),
            },
        };

        for (error, said) in [
            (
                io("flush to disk:"),
                "a change could not be flushed to disk",
            ),
            (
                io("failed to write the restored database to"),
                "the restored database could not be written",
            ),
            (write, "the list of backup points could not be written"),
        ] {
            let RowReport::Failed { reason, .. } = report_of(&error.into()) else {
                panic!("the restore did not run: {said}");
            };

            assert_eq!(
                reason.lines().next(),
                Some(format!("{said}: no space").as_str())
            );
        }
    }

    #[test]
    fn a_restore_that_is_not_yet_on_disk_is_not_said_to_have_failed() {
        let unflushed = BackupError::FlushReplacedDatabase(std::io::Error::other("no space"));

        let RowReport::Reported {
            level: Level::Warning,
            report,
            ..
        } = report_of(&unflushed.into())
        else {
            panic!("the restored backup is reported with a warning");
        };

        assert!(
            report.starts_with("The backup was restored with a warning: the backup was restored"),
            "{report}"
        );
    }
}
