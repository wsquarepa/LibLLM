//! Replace database from file… of Settings › Data & security (ADR-0003, ADR-0024).
//!
//! The platform's open dialog chooses a plaintext copy, as Export database or `admc db dump`
//! writes it, and its schema version is checked off the foreground: a copy of another version is
//! refused in Settings and nothing else happens. A danger confirmation then names the file. Once
//! it is confirmed, the replace runs as the database replace data operation with the database
//! lent to its worker (see [`AppView::lend_database`]), which takes the mandatory backup and
//! replaces the database only when the backup succeeded. Until then, closing the file dialog or
//! answering Cancel leaves everything as it was.

use std::path::{Path, PathBuf};

use adamantine_app::data_operation::DataOperation;
use adamantine_app::database_replace::{self, DatabaseReplaceError};
use adamantine_core::text::error_chain;
use gpui::{Context, PathPromptOptions, Window};

use super::closing::CloseProgress;
use super::{AppView, feedback};
use crate::confirm;
use crate::tokio_bridge::{self, TokioBridgeError};

const REPLACE_TITLE: &str = "Replace database";
const REPLACE_VERB: &str = "Replace";
const REPLACE_PROGRESS: &str =
    "Replacing the database… The window takes input again when it is done.";
const STREAMING_NOTE: &str = "Wait for the reply to finish before replacing the database.";
const REPLACED: &str =
    "The database is replaced. A backup point of the data it replaced was taken first.";
const PROBLEM_TITLE: &str = "The database was not replaced";

/// What the confirmation says about replacing the database with the copy at `copy`.
fn consequence(copy: &Path) -> String {
    format!(
        "Replace your data with the copy in {}? Your current data is replaced, after a backup \
         point of it is taken.",
        copy.display()
    )
}

/// What Settings says about a copy that cannot replace the database.
fn refusal(error: &DatabaseReplaceError) -> String {
    match error {
        DatabaseReplaceError::SchemaMismatch { found, expected } => format!(
            "That copy has schema version {found}, and this version of the app uses {expected}. \
             Only a copy of the same version can replace the database."
        ),
        other => format!(
            "That file cannot replace the database: {}",
            error_chain(other)
        ),
    }
}

impl AppView {
    /// Asks for the copy to replace the database with in the platform's open dialog, or says
    /// inline why the database cannot be replaced now.
    pub(super) fn choose_replacement_database(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(note) = self.loan_refusal(STREAMING_NOTE, cx) {
            self.report_loan_problem(PROBLEM_TITLE, note, window, cx);
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(REPLACE_VERB.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match chosen.await {
                Ok(chosen) => chosen.map(|paths| paths.and_then(|paths| paths.into_iter().next())),
                Err(error) => Err(error.into()),
            };
            this.update_in(cx, |view, window, cx| match chosen {
                Ok(Some(copy)) => view.check_replacement(copy, window, cx),
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.replace_database_dialog");
                    let message = format!("The file dialog did not open: {error:#}");
                    view.report_loan_problem(PROBLEM_TITLE, message, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Checks the schema version of `copy` off the foreground, then asks whether to replace the
    /// database with it, or says inline why it cannot.
    fn check_replacement(&mut self, copy: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let checked = tokio_bridge::spawn_blocking(cx, {
            let copy = copy.clone();
            move || database_replace::check_copy_version(&copy)
        });
        cx.spawn_in(window, async move |this, cx| {
            let checked = checked.await;
            this.update_in(cx, |view, window, cx| {
                view.replacement_checked(copy, checked, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn replacement_checked(
        &mut self,
        copy: PathBuf,
        checked: Result<Result<(), DatabaseReplaceError>, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_progress == CloseProgress::BackingUp {
            return;
        }
        let problem = match checked {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(refusal(&error)),
            Err(error) => Some(format!(
                "The file could not be checked: {}",
                error_chain(&error)
            )),
        };
        if let Some(problem) = problem {
            tracing::info!(copy = %copy.display(), problem = %problem, result = "refused", "app_view.replace_database");
            self.report_loan_problem(PROBLEM_TITLE, problem, window, cx);
            return;
        }
        let this = cx.weak_entity();
        confirm::destructive(
            REPLACE_TITLE,
            consequence(&copy),
            REPLACE_VERB,
            window,
            cx,
            move |window, cx| {
                let copy = copy.clone();
                this.update(cx, |view, cx| view.replace_database(copy, window, cx))
                    .ok();
            },
        );
    }

    /// Begins the database replace data operation and replaces the database with `copy`, the
    /// mandatory backup first, with the `[backup]` settings `config.toml` holds once the settings
    /// changes asked for so far are written. A refusal is reported inline and nothing is
    /// replaced.
    fn replace_database(&mut self, copy: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.after_settings_writes(
            move |view, window, cx| view.replace_with_saved_settings(copy, window, cx),
            window,
            cx,
        );
    }

    fn replace_with_saved_settings(
        &mut self,
        copy: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(note) = self.loan_refusal(STREAMING_NOTE, cx) {
            self.report_loan_problem(PROBLEM_TITLE, note, window, cx);
            return;
        }
        let operation = match self.data_operations.begin(DataOperation::DatabaseReplace) {
            Ok(operation) => operation,
            Err(busy) => {
                self.report_loan_problem(PROBLEM_TITLE, busy.to_string(), window, cx);
                return;
            }
        };
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                drop(operation);
                let message = format!(
                    "The backup settings could not be read, so the database was not replaced: {}",
                    error_chain(&error)
                );
                self.report_loan_problem(PROBLEM_TITLE, message, window, cx);
                return;
            }
        };
        tracing::info!(copy = %copy.display(), "app_view.replace_database");
        let lent = self.lend_database(
            operation,
            REPLACE_PROGRESS,
            move |path, keys| database_replace::replace_database(path, keys, &copy, &backup),
            Self::finish_replace,
            window,
            cx,
        );
        if let Err(nothing) = lent {
            tracing::error!(error = %error_chain(&nothing), "app_view.replace_database");
            let message = format!("The database was not replaced: {nothing}");
            self.report_loan_problem(PROBLEM_TITLE, message, window, cx);
        }
    }

    fn finish_replace(
        &mut self,
        outcome: Result<(), DatabaseReplaceError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(()) => {
                tracing::info!(result = "replaced", "app_view.replace_database");
                feedback::success(REPLACED, window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.replace_database");
                if let DatabaseReplaceError::IndexUnavailable(unavailable) = &error {
                    self.set_backup_index_unavailable(Some(unavailable.clone()), cx);
                }
                let message = format!("The database was not replaced: {}", error_chain(&error));
                self.report_loan_problem(PROBLEM_TITLE, message, window, cx);
            }
        }
    }
}
