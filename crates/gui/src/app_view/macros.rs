//! Macro storage for the Library and expansion for the composer.

use adamantine_app::macros::{self, MacroExport};
use adamantine_core::macros::expand;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use gpui::{App, Context, Entity, Window};

use super::export_file::ExportFile;
use super::library::LibraryStart;
use super::worker::{DATABASE_CLOSED, WorkSlot, read_database};
use super::{AppView, Screen, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Library, MacroDraft, MacroRequest};

static MACRO_WORK: WorkSlot<MacroRequest> = WorkSlot {
    running: |view| &mut view.macro_work,
    busy: "Another change to Macros is under way. Try again once it ends.",
};

fn report_export_failure(error: &anyhow::Error, window: &mut Window, cx: &mut App) {
    tracing::error!(error = %error_chain(error.as_ref()), "app_view.macro_export");
    feedback::failure(
        "Could not export the macro",
        format!("{error:#}"),
        window,
        cx,
    );
}

impl AppView {
    pub(super) fn open_macros(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library(window, cx);
        if let Some(library) = &self.library {
            library.update(cx, |library, cx| library.browse_macros(window, cx));
        }
    }

    pub(super) fn show_library_macros(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            library.update(cx, |library, cx| {
                library.show_macros(Err(anyhow::Error::msg(DATABASE_CLOSED)), None, cx)
            });
            return;
        };
        let reading = read_database(cx, location, macros::list);
        let library = library.downgrade();
        self.library_macros_reading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update(cx, |view, cx| {
                library
                    .update(cx, |library, cx| library.show_macros(listed, None, cx))
                    .ok();
                view.library_macros_reading = None;
            })
            .ok();
        }));
    }

    pub(super) fn library_macro_request(
        &mut self,
        library: &Entity<Library>,
        request: &MacroRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            MacroRequest::Save(draft) => self.save_macro(library, draft.clone(), window, cx),
            MacroRequest::Export(name) => self.export_macro(name, window, cx),
            MacroRequest::Delete(name) => self.confirm_macro_deletion(library, name, window, cx),
        }
    }

    /// Reads the Macro, asks where to save it with the platform's dialog, writes its file there
    /// and toasts the path. A cancelled dialog does nothing.
    fn export_macro(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.to_owned();
        self.request_work(
            &MACRO_WORK,
            MacroRequest::Export(name.clone()),
            move |db| macros::export(db, &name),
            move |view, exported, window, cx| match exported {
                Ok(MacroExport {
                    name,
                    file_name,
                    json,
                }) => {
                    let export = ExportFile {
                        name,
                        file_name,
                        json,
                    };
                    view.save_export_file(export, report_export_failure, window, cx);
                }
                Err(error) => report_export_failure(&error, window, cx),
            },
            window,
            cx,
        );
    }

    fn save_macro(
        &mut self,
        library: &Entity<Library>,
        draft: MacroDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let name = draft.stored.name.clone();
        self.request_work(
            &MACRO_WORK,
            MacroRequest::Save(draft.clone()),
            move |db| {
                match draft.original_name {
                    Some(original) => macros::update(db, &original, &draft.stored)?,
                    None => macros::create(db, &draft.stored)?,
                }
                Ok::<_, DbError>(macros::list(db))
            },
            move |view, saved, window, cx| match saved {
                Ok(listed) => {
                    view.library_macros_reading = None;
                    library.update(cx, |library, cx| {
                        library.show_macros(listed.map_err(Into::into), Some(&name), cx);
                        library.macro_saved(window, cx);
                    });
                }
                Err(error) => {
                    let at_name = matches!(
                        error.downcast_ref::<DbError>(),
                        Some(DbError::MacroNameInUse { .. } | DbError::InvalidMacroName { .. })
                    );
                    library.update(cx, |library, cx| {
                        library.macro_save_refused(format!("{error:#}"), at_name, window, cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    fn confirm_macro_deletion(
        &mut self,
        library: &Entity<Library>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let library = library.downgrade();
        let name = name.to_owned();
        confirm::destructive_reported(
            "Delete macro",
            format!("Delete the macro {name:?}? This cannot be undone."),
            "Delete macro",
            window,
            cx,
            move |reported, window, cx| {
                this.update(cx, |view, cx| {
                    view.delete_macro(library.clone(), name.clone(), reported, window, cx);
                })
                .ok();
            },
        );
    }

    fn delete_macro(
        &mut self,
        library: gpui::WeakEntity<Library>,
        name: String,
        reported: Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.macro_work.is_some() {
            reported.refuse(MACRO_WORK.busy, window, cx);
            return;
        }
        self.request_work(
            &MACRO_WORK,
            MacroRequest::Delete(name.clone()),
            move |db| {
                macros::delete(db, &name)?;
                Ok::<_, DbError>(macros::list(db))
            },
            move |view, deleted, window, cx| match deleted {
                Ok(listed) => {
                    view.library_macros_reading = None;
                    reported.finish(window, cx);
                    library
                        .update(cx, |library, cx| {
                            library.show_macros(listed.map_err(Into::into), None, cx);
                            library.return_after_macro_delete(window, cx);
                        })
                        .ok();
                }
                Err(error) => reported.fail(format!("{error:#}"), window, cx),
            },
            window,
            cx,
        );
    }

    /// Expands a named invocation and gives its outcome back to the composer that submitted it.
    pub(super) fn run_macro(
        &mut self,
        invocation: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            self.chat.update(cx, |chat, cx| {
                chat.complete_macro(
                    invocation,
                    Err(anyhow::Error::msg(DATABASE_CLOSED)),
                    window,
                    cx,
                );
            });
            return;
        };
        // The generic parser trims command arguments. The whole-argument placeholder keeps
        // every character after the first separator after the Macro name.
        let raw = invocation
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim_start());
        let (name, arguments) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
        let (name, arguments) = (name.to_owned(), arguments.to_owned());
        let reading = read_database(cx, location, move |db| -> anyhow::Result<String> {
            let stored = macros::find(db, &name)?
                .ok_or_else(|| anyhow::anyhow!("Unknown macro \"{name}\"."))?;
            let text = expand(&stored.template, &arguments)?;
            anyhow::ensure!(
                !text.trim().is_empty(),
                "Macro \"{name}\" expanded to an empty message."
            );
            Ok(text)
        });
        let invocation = invocation.to_owned();
        let session = self.open_session_id().map(str::to_owned);
        self.macro_reading = Some(cx.spawn_in(window, async move |this, cx| {
            let expansion = reading.await;
            this.update_in(cx, |view, window, cx| {
                view.macro_reading = None;
                if matches!(view.screen, Screen::Main)
                    && view.open_session_id() == session.as_deref()
                {
                    view.chat.update(cx, |chat, cx| {
                        chat.complete_macro(&invocation, expansion, window, cx);
                    });
                }
            })
            .ok();
        }));
    }

    /// Reads the Macros the command drawer lists, off the foreground, and gives them to the
    /// composer, which drops them when it has left Macro mode since asking.
    pub(super) fn list_macros_for_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(location) = self.database_location() else {
            self.chat.update(cx, |chat, cx| {
                chat.show_macro_list(Err(anyhow::Error::msg(DATABASE_CLOSED)), cx);
            });
            return;
        };
        let reading = read_database(cx, location, macros::list);
        self.macro_list_reading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update(cx, |view, cx| {
                view.macro_list_reading = None;
                view.chat
                    .update(cx, |chat, cx| chat.show_macro_list(listed, cx));
            })
            .ok();
        }));
    }

    /// Opens Library › Macros at a new draft, which Save and Cancel leave for the composer.
    pub(super) fn open_new_macro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library_editing(LibraryStart::NewMacro, window, cx);
    }

    /// Whether the composer or Library still has Macro database work in flight.
    #[doc(hidden)]
    pub fn macros_busy(&self) -> bool {
        self.macro_reading.is_some()
            || self.macro_list_reading.is_some()
            || self.library_macros_reading.is_some()
            || self.macro_work.is_some()
    }
}
