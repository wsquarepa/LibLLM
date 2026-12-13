//! Macro storage for the Library and expansion for the composer.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use adamantine_app::macros;
use adamantine_core::macros::Macro;
use adamantine_core::text::{error_chain, folded_name};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Window};

use super::export::report_export_failure;
use super::library::LibraryStart;
use super::library::refusal;
use super::work::{Exported, Read};
use super::{AppView, Screen};
use crate::confirm::{self, Reported};
use crate::library::{EditorId, Library, MacroDraft, MacroEditor, MacroRequest};

/// What a Macro submission's lookup waits on before it reads: it goes on once the paired
/// [`MacroLookupHold`] is dropped.
pub(super) type LookupGate = Arc<Mutex<Receiver<()>>>;

/// Keeps every Macro submission's lookup waiting until it is dropped.
#[doc(hidden)]
pub struct MacroLookupHold {
    _release: Sender<()>,
}

const MACRO_EXPORT_FAILED: &str = "Could not export the macro";
const INVALID_TEMPLATE_EXPORTED: &str =
    "Its template is not valid, so importing the file is refused until the template is fixed";

impl AppView {
    pub(super) fn open_macros(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library(window, cx);
        if let Some(library) = self.library() {
            library.update(cx, |library, cx| library.browse_macros(window, cx));
        }
    }

    pub(super) fn show_library_macros(
        &mut self,
        library: &Entity<Library>,
        cx: &mut Context<Self>,
    ) {
        let library = library.downgrade();
        self.read(
            Read::LibraryMacros,
            Database::list_macros,
            move |_, listed, _, cx| {
                library
                    .update(cx, |library, cx| library.show_macros(listed, cx))
                    .ok();
            },
            cx,
        );
    }

    /// Shows the Macros as a change left them in the Library.
    fn macros_changed(&mut self, listed: Result<Vec<Macro>, DbError>, cx: &mut Context<Self>) {
        // A reading still under way may predate the change.
        self.work.forget_read(&Read::LibraryMacros);
        if let Some(library) = self.library() {
            library.update(cx, |library, cx| {
                library.show_macros(listed.map_err(Into::into), cx);
            });
        }
    }

    pub(super) fn library_macro_request(
        &mut self,
        library: &Entity<Library>,
        request: &MacroRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            MacroRequest::Save(editor, draft) => {
                self.save_macro(library, *editor, draft.clone(), cx);
            }
            MacroRequest::Export(name) => self.export_macro(name, cx),
            MacroRequest::Delete(name) => self.confirm_macro_deletion(library, name, window, cx),
        }
    }

    /// Reads the Macro, asks where to save it with the platform's dialog, writes its file there
    /// and toasts the path. A cancelled dialog does nothing.
    fn export_macro(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.to_owned();
        self.read(
            Read::Export(Exported::Macro(name.clone())),
            move |db| macros::export(db, &name),
            move |view, exported, window, cx| match exported {
                Ok(export) => {
                    let caveat = export.template_error.map(|_| INVALID_TEMPLATE_EXPORTED);
                    view.save_export(export.file, MACRO_EXPORT_FAILED, caveat, window, cx);
                }
                Err(error) => report_export_failure(MACRO_EXPORT_FAILED, &error, window, cx),
            },
            cx,
        );
    }

    fn save_macro(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: MacroDraft,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let asked = MacroRequest::Save(editor, draft.clone());
        let MacroDraft {
            original_name,
            stored,
        } = draft;
        let written = stored.clone();
        self.write(
            asked,
            move |db| {
                match original_name {
                    Some(original) => db.update_macro(&original, &written)?,
                    None => db.insert_macro(&written)?,
                }
                Ok::<_, DbError>(db.list_macros())
            },
            move |view, saved, window, cx| match saved {
                Ok(listed) => {
                    tracing::info!("app_view.macro_save");
                    view.macros_changed(listed, cx);
                    library.update(cx, |library, cx| {
                        let name = folded_name(&stored.name);
                        library.saved::<MacroEditor>(
                            editor,
                            stored,
                            |library, _, cx| library.select_macro(name, cx),
                            window,
                            cx,
                        );
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.macro_save");
                    library.update(cx, |library, cx| {
                        library.refused(editor, refusal(&error), window, cx);
                    });
                }
            },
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
            move |reported, _, cx| {
                this.update(cx, |view, cx| {
                    view.delete_macro(library.clone(), name.clone(), reported, cx);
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
        cx: &mut Context<Self>,
    ) {
        self.write(
            MacroRequest::Delete(name.clone()),
            move |db| {
                db.delete_macro(&name)?;
                Ok::<_, DbError>(db.list_macros())
            },
            move |view, deleted, window, cx| match deleted {
                Ok(listed) => {
                    tracing::info!("app_view.macro_delete");
                    view.macros_changed(listed, cx);
                    reported.finish(window, cx);
                    library
                        .update(cx, |library, cx| {
                            library.return_after_macro_delete(window, cx)
                        })
                        .ok();
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.macro_delete");
                    reported.fail(format!("{error:#}"), window, cx);
                }
            },
            cx,
        );
    }

    /// Expands a named invocation and gives its outcome back to the composer that submitted it.
    pub(super) fn run_macro(&mut self, invocation: &str, cx: &mut Context<Self>) {
        let invocation = invocation.to_owned();
        let typed = invocation.clone();
        let gate = self.macro_lookup_gate.clone();
        let session = self.open_session_id().map(str::to_owned);
        self.read(
            Read::MacroExpansion,
            move |db| {
                if let Some(gate) = gate {
                    // A disconnected channel is the release.
                    gate.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recv()
                        .ok();
                }
                macros::expand_invocation(db, &typed)
            },
            move |view, expansion, window, cx| {
                if matches!(view.screen, Screen::Main)
                    && view.open_session_id() == session.as_deref()
                {
                    view.chat.update(cx, |chat, cx| {
                        chat.complete_macro(&invocation, expansion, window, cx);
                    });
                }
            },
            cx,
        );
    }

    /// Reads the Macros the command drawer lists, off the foreground, and gives them to the
    /// composer, which drops them when it has left Macro mode since asking.
    pub(super) fn list_macros_for_drawer(&mut self, cx: &mut Context<Self>) {
        self.read(
            Read::MacroDrawer,
            Database::list_macros,
            |view, listed, window, cx| {
                view.chat
                    .update(cx, |chat, cx| chat.show_macro_list(listed, window, cx));
            },
            cx,
        );
    }

    /// Opens Library › Macros at a new draft, which Save and Cancel leave for the composer.
    pub(super) fn open_new_macro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library_editing(LibraryStart::NewMacro, window, cx);
    }

    /// Holds the lookups of Macro submissions made from now until the returned hold is dropped, so
    /// a test can change the Session or screen while one is under way.
    #[doc(hidden)]
    pub fn hold_macro_lookups(&mut self) -> MacroLookupHold {
        let (sender, receiver) = channel();
        self.macro_lookup_gate = Some(Arc::new(Mutex::new(receiver)));
        MacroLookupHold { _release: sender }
    }
}
