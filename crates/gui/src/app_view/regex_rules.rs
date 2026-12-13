//! The database work behind Library › Regex rules: each change is stored off the foreground as
//! soon as it is asked for, then the rules are read again so the Library lists them and the chat
//! shows its messages with them.

use adamantine_app::regex_rules;
use adamantine_core::regex_rules::StoredRegexRule;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::work::Read;
use super::{AppView, feedback};
use crate::confirm;
use crate::library::{Kind, Library, Refusal, RegexDraft, RegexEditor, RegexRequest};

/// The stored rules, or why they could not be listed.
type Listed = Result<Vec<StoredRegexRule>, DbError>;

/// A stored change: the rules as it left them, and the rule the cursor moves to.
struct Stored {
    rules: Vec<StoredRegexRule>,
    select: Option<Uuid>,
}

fn list_rules(db: &Database) -> Listed {
    db.list_regex_rules().inspect_err(|error| {
        tracing::error!(error = %error_chain(error), "app_view.list_regex_rules");
    })
}

/// What a delete confirmation asks about the rule `number` in the order the rules run.
fn deletion_question(number: usize, name: &str) -> String {
    format!("Delete rule {number}, {name}? This cannot be undone.")
}

/// Whether the Library shows `request` as made as soon as it is asked for, rather than once the
/// rules are listed again.
fn shown_at_once(request: &RegexRequest) -> bool {
    match request {
        RegexRequest::Move { .. } | RegexRequest::SetEnabled { .. } => true,
        RegexRequest::Save(..) | RegexRequest::Duplicate(_) | RegexRequest::Delete { .. } => false,
    }
}

/// What the Library says when `request` was not stored: above its list what could not be done and
/// why, and for a Save only why, since its editor or the title of its toast says what.
fn failure_message(request: &RegexRequest, error: &anyhow::Error) -> String {
    let what = match request {
        RegexRequest::SetEnabled { enabled: true, .. } => "Could not turn the rule on",
        RegexRequest::SetEnabled { enabled: false, .. } => "Could not turn the rule off",
        RegexRequest::Save(..) => return format!("{error:#}"),
        RegexRequest::Duplicate(_) => "Could not duplicate the rule",
        RegexRequest::Move { .. } => "Could not move the rule",
        RegexRequest::Delete { .. } => "Could not delete the rule",
    };
    format!("{what}: {error:#}")
}

fn store(db: &mut Database, request: &RegexRequest) -> Result<Stored, DbError> {
    let select = match request {
        RegexRequest::SetEnabled { id, enabled } => {
            db.set_regex_rule_enabled(*id, *enabled)?;
            None
        }
        RegexRequest::Save(_, RegexDraft { id: Some(id), rule }) => {
            db.update_regex_rule(*id, rule)?;
            Some(*id)
        }
        RegexRequest::Save(_, RegexDraft { id: None, rule }) => {
            Some(regex_rules::create(db, rule)?)
        }
        RegexRequest::Duplicate(id) => Some(regex_rules::duplicate(db, *id)?),
        RegexRequest::Move { id, followers } => {
            db.move_regex_rule(*id, followers)?;
            None
        }
        RegexRequest::Delete { id, .. } => {
            db.delete_regex_rule(*id)?;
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
        cx: &mut Context<Self>,
    ) {
        let library = library.downgrade();
        self.read(
            Read::LibraryRegexRules,
            list_rules,
            move |_, listed, window, cx| {
                library
                    .update(cx, |library, cx| {
                        library.show_regex_rules(listed, window, cx);
                    })
                    .ok();
            },
            cx,
        );
    }

    pub(super) fn library_regex_request(
        &mut self,
        library: &Entity<Library>,
        request: &RegexRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RegexRequest::Delete { number, name, .. } = request else {
            self.store_regex_change(library.clone(), request.clone(), cx);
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
            move |_, cx| {
                let (library, request) = (library.clone(), request.clone());
                this.update(cx, |view, cx| view.store_regex_change(library, request, cx))
                    .ok();
            },
        );
    }

    /// Stores `request`, then lists the rules it left in the Library and shows the chat with them.
    /// After a change the Library [shows at once](shown_at_once), that waits for the last such
    /// change asked for: the rules stored so far would take the later ones off the screen.
    fn store_regex_change(
        &mut self,
        library: Entity<Library>,
        request: RegexRequest,
        cx: &mut Context<Self>,
    ) {
        let asked = request.clone();
        self.write(
            request.clone(),
            move |db| store(db, &asked),
            move |view, stored, window, cx| match (stored, &request) {
                (Ok(_), request) if shown_at_once(request) && view.rules_shown_ahead() => {}
                (Ok(Stored { rules, select }), _) => {
                    view.regex_rules_changed(Ok(rules), window, cx);
                    if let Some(id) = select {
                        library.update(cx, |library, cx| match request {
                            RegexRequest::Save(editor, RegexDraft { rule, .. }) => {
                                library.saved::<RegexEditor>(
                                    editor,
                                    RegexDraft { id: Some(id), rule },
                                    |library, window, cx| {
                                        library.select_regex_rule(id, window, cx);
                                    },
                                    window,
                                    cx,
                                );
                            }
                            _ => library.select_regex_rule(id, window, cx),
                        });
                    }
                }
                (Err(error), _) => view.regex_change_failed(&library, &request, &error, window, cx),
            },
            cx,
        );
    }

    /// Whether the Library shows a change to the rules that is still being stored.
    fn rules_shown_ahead(&self) -> bool {
        self.work
            .last_asked::<RegexRequest>()
            .is_some_and(shown_at_once)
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
        self.work.forget_read(&Read::LibraryRegexRules);
        if let Some(library) = self.library.clone() {
            library.update(cx, |library, cx| {
                library.show_regex_rules(listed, window, cx);
            });
        }
    }

    /// Says why `request` was not stored in the Library that asked, inside the editor for a Save
    /// and above its list otherwise, or in a toast once that editor or Library has closed. A change
    /// the Library already shows is undone by reading the rules again, unless a later one it shows
    /// is still being stored, which ends with a listing of its own.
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
        if shown_at_once(request) && !self.rules_shown_ahead() {
            self.read(
                Read::LibraryRegexRules,
                list_rules,
                Self::regex_rules_changed,
                cx,
            );
        }
        if let RegexRequest::Save(editor, _) = request {
            library.update(cx, |library, cx| {
                library.refused(*editor, Refusal::Form(message), window, cx);
            });
        } else if self.shows_library(library) {
            library.update(cx, |library, cx| {
                library.regex_change_failed(request, message, cx);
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
                RegexRequest::Move {
                    id,
                    followers: Vec::new(),
                },
                "Could not move the rule: the disk is full",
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
