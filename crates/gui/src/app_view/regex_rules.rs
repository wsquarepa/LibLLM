//! The database work behind Library › Regex rules: each change is stored off the foreground as
//! soon as it is asked for, then the rules are read again so the Library lists them and the chat
//! shows its messages with them.

use std::collections::VecDeque;

use adamantine_app::regex_rules;
use adamantine_core::regex_rules::StoredRegexRule;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Task, Window};
use uuid::Uuid;

use super::work::DATABASE_CLOSED;
use super::work::run_blocking;
use super::worker::read_database;
use super::{AppView, feedback};
use crate::confirm;
use crate::library::{Kind, Library, RegexDraft, RegexRequest};

const REGEX_WORK_BUSY: &str =
    "Another change to the regex rules is under way. Try again once it ends.";

/// A move the Library already shows that waits for the running move to be stored.
struct WaitingMove {
    id: Uuid,
    /// The index the rule ends at.
    to: usize,
}

/// The work behind Library › Regex rules. It keeps its own queue rather than a
/// [`super::worker::WorkSlot`], which refuses whatever is asked while its work runs: moves made
/// while a move is stored wait their turn instead, in the order the user made them.
#[derive(Default)]
pub(super) struct RegexWork {
    /// The change being stored.
    running: Option<RegexRequest>,
    waiting_moves: VecDeque<WaitingMove>,
    /// The latest reading of the rules. Replacing it drops what it would still have shown.
    reading: Option<Task<()>>,
}

/// The stored rules, or why they could not be listed.
type Listed = Result<Vec<StoredRegexRule>, DbError>;

/// A stored change: the rules as it left them, and the rule the cursor moves to.
struct Stored {
    rules: Vec<StoredRegexRule>,
    select: Option<Uuid>,
}

fn list_rules(db: &Database) -> Listed {
    regex_rules::list(db).inspect_err(|error| {
        tracing::error!(error = %error_chain(error), "app_view.list_regex_rules");
    })
}

/// What a delete confirmation asks about the rule `number` in the order the rules run.
fn deletion_question(number: usize, name: &str) -> String {
    format!("Delete rule {number}, {name}? This cannot be undone.")
}

/// What the Library says when `request` was not stored: inside the open editor for a Save, above
/// its list otherwise.
fn failure_message(request: &RegexRequest, error: &anyhow::Error) -> String {
    let what = match request {
        RegexRequest::SetEnabled { enabled: true, .. } => "Could not turn the rule on",
        RegexRequest::SetEnabled { enabled: false, .. } => "Could not turn the rule off",
        RegexRequest::Save(_) => "Could not save the rule",
        RegexRequest::Duplicate(_) => "Could not duplicate the rule",
        RegexRequest::Move { .. } => "Could not move the rule",
        RegexRequest::Delete { .. } => "Could not delete the rule",
    };
    format!("{what}: {error:#}")
}

fn store(db: &mut Database, request: &RegexRequest) -> Result<Stored, DbError> {
    let select = match request {
        RegexRequest::SetEnabled { id, enabled } => {
            regex_rules::set_enabled(db, *id, *enabled)?;
            None
        }
        RegexRequest::Save(RegexDraft { id: Some(id), rule }) => {
            regex_rules::update(db, *id, rule)?;
            Some(*id)
        }
        RegexRequest::Save(RegexDraft { id: None, rule }) => Some(regex_rules::create(db, rule)?),
        RegexRequest::Duplicate(id) => Some(regex_rules::duplicate(db, *id)?),
        RegexRequest::Move { id, to } => {
            regex_rules::move_to(db, *id, *to)?;
            None
        }
        RegexRequest::Delete { id, .. } => {
            regex_rules::delete(db, *id)?;
            None
        }
    };
    // A change whose rules cannot be listed again fails, so the Library and the chat never show
    // rules older than the ones stored without saying so.
    Ok(Stored {
        rules: list_rules(db)?,
        select,
    })
}

impl AppView {
    /// Opens the Library on its Regex rules.
    pub(super) fn open_regex_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library(window, cx);
        if let Some(library) = self.library.clone() {
            library.update(cx, |library, cx| {
                library.switch_kind(Kind::RegexRule, window, cx)
            });
        }
    }

    /// Lists the stored rules in the Library, read off the foreground.
    pub(super) fn show_library_regex_rules(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            library.update(cx, |library, cx| {
                library.show_regex_rules(Err(anyhow::Error::msg(DATABASE_CLOSED)), window, cx);
            });
            return;
        };
        let reading = read_database(cx, location, list_rules);
        let library = library.downgrade();
        self.regex_work.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update_in(cx, |view, window, cx| {
                library
                    .update(cx, |library, cx| {
                        library.show_regex_rules(listed, window, cx);
                    })
                    .ok();
                view.regex_work.reading = None;
            })
            .ok();
        }));
    }

    /// Reads the stored rules again, off the foreground, and shows them in the Library and the
    /// chat: after a move was not stored, the order the rules really have.
    fn reread_regex_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(location) = self.database_location() else {
            return;
        };
        let reading = read_database(cx, location, list_rules);
        self.regex_work.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update_in(cx, |view, window, cx| {
                view.regex_rules_changed(listed, window, cx);
            })
            .ok();
        }));
    }

    /// Whether the regex rules are still being read or changed.
    #[doc(hidden)]
    pub fn regex_rules_busy(&self) -> bool {
        self.regex_work.running.is_some() || self.regex_work.reading.is_some()
    }

    pub(super) fn library_regex_request(
        &mut self,
        library: &Entity<Library>,
        request: &RegexRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RegexRequest::Delete { number, name, .. } = request else {
            self.store_regex_change(library.clone(), request.clone(), window, cx);
            return;
        };
        let this = cx.weak_entity();
        let library = library.clone();
        let request = request.clone();
        confirm::destructive(
            "Delete rule",
            deletion_question(*number, name),
            "Delete rule",
            window,
            cx,
            move |window, cx| {
                let (library, request) = (library.clone(), request.clone());
                this.update(cx, |view, cx| {
                    view.store_regex_change(library, request, window, cx);
                })
                .ok();
            },
        );
    }

    /// Stores `request` off the foreground on a connection of its own, then lists the rules it
    /// left in the Library and shows the chat with them. A move made while a move runs waits
    /// for it, so that moves are stored one at a time in the order they were made. Otherwise a
    /// request equal to the one running is dropped, since the running one answers it, and any
    /// other made meanwhile, a second duplicate of the same rule included, fails at once with
    /// [`REGEX_WORK_BUSY`].
    fn store_regex_change(
        &mut self,
        library: Entity<Library>,
        request: RegexRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = &self.regex_work.running {
            let moving = matches!(running, RegexRequest::Move { .. });
            let answered = *running == request && !matches!(request, RegexRequest::Duplicate(_));
            match request {
                RegexRequest::Move { id, to } if moving => {
                    self.regex_work
                        .waiting_moves
                        .push_back(WaitingMove { id, to });
                }
                _ if answered => {}
                _ => {
                    let busy = anyhow::Error::msg(REGEX_WORK_BUSY);
                    self.regex_change_failed(&library, &request, &busy, window, cx);
                }
            }
            return;
        }
        self.run_regex_change(library, request, window, cx);
    }

    /// Stores `request`, which nothing else is storing, as [`Self::store_regex_change`] says.
    fn run_regex_change(
        &mut self,
        library: Entity<Library>,
        request: RegexRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, key)) = self.database_location() else {
            let closed = anyhow::Error::msg(DATABASE_CLOSED);
            self.regex_change_failed(&library, &request, &closed, window, cx);
            return;
        };
        self.regex_work.running = Some(request.clone());
        // The change lists the rules once stored, which a reading under way may predate.
        self.regex_work.reading = None;
        let asked = request.clone();
        let working = run_blocking(cx, move || -> Result<Stored, DbError> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            store(&mut db, &asked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = working.await;
            this.update_in(cx, |view, window, cx| {
                view.regex_work.running = None;
                match outcome {
                    // The Library already shows the waiting moves, so the rules are listed once
                    // the last is stored.
                    Ok(_) if !view.regex_work.waiting_moves.is_empty() => {
                        if let Some(WaitingMove { id, to }) =
                            view.regex_work.waiting_moves.pop_front()
                        {
                            view.run_regex_change(
                                library,
                                RegexRequest::Move { id, to },
                                window,
                                cx,
                            );
                        }
                    }
                    Ok(Stored { rules, select }) => {
                        view.regex_rules_changed(Ok(rules), window, cx);
                        if let Some(id) = select {
                            library.update(cx, |library, cx| match request {
                                RegexRequest::Save(_) => library.regex_rule_saved(id, window, cx),
                                _ => library.select_regex_rule(id, window, cx),
                            });
                        }
                    }
                    Err(error) => view.regex_change_failed(&library, &request, &error, window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows the rules as a change left them in the Library and in the open chat.
    fn regex_rules_changed(
        &mut self,
        listed: anyhow::Result<Vec<StoredRegexRule>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(rules) = &listed {
            self.use_regex_rules(rules.iter().map(|stored| stored.rule.clone()).collect(), cx);
        }
        // A reading still under way may predate the change.
        self.regex_work.reading = None;
        if let Some(library) = self.library.clone() {
            library.update(cx, |library, cx| {
                library.show_regex_rules(listed, window, cx);
            });
        }
    }

    /// Says why `request` was not stored in the Library that asked, inside its open editor for a
    /// Save and above its list otherwise, or in a toast once that Library has closed. A move not
    /// stored drops the moves waiting after it, which the Library shows on top of it, and the
    /// rules are read again, unless a change still runs, whose own listing shows them.
    fn regex_change_failed(
        &mut self,
        library: &Entity<Library>,
        request: &RegexRequest,
        error: &anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.regex_rule_change");
        let message = failure_message(request, error);
        if let RegexRequest::Move { .. } = request {
            self.regex_work.waiting_moves.clear();
            if self.regex_work.running.is_none() {
                self.reread_regex_rules(window, cx);
            }
        }
        if self.library.as_ref() == Some(library) {
            library.update(cx, |library, cx| {
                library.regex_change_failed(request, message, window, cx);
            });
        } else {
            feedback::failure("Could not change the regex rules", message, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_says_which_change_was_not_stored() {
        let error = anyhow::Error::msg("the disk is full");
        let id = Uuid::nil();
        let cases = [
            (
                RegexRequest::SetEnabled { id, enabled: true },
                "Could not turn the rule on: the disk is full",
            ),
            (
                RegexRequest::SetEnabled { id, enabled: false },
                "Could not turn the rule off: the disk is full",
            ),
            (
                RegexRequest::Duplicate(id),
                "Could not duplicate the rule: the disk is full",
            ),
            (
                RegexRequest::Move { id, to: 0 },
                "Could not move the rule: the disk is full",
            ),
            (
                RegexRequest::Save(RegexDraft::default()),
                "Could not save the rule: the disk is full",
            ),
            (
                RegexRequest::Delete {
                    id,
                    number: 1,
                    name: "a".to_owned(),
                },
                "Could not delete the rule: the disk is full",
            ),
        ];
        for (request, message) in cases {
            assert_eq!(failure_message(&request, &error), message);
        }
    }
}
