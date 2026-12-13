//! Macros for the composer: their expansion, the command drawer's list, and the Library opened at
//! them.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use adamantine_app::macros;
use adamantine_storage::db::Database;
use gpui::{Context, Window};

use super::library::LibraryStart;
use super::work::Read;
use super::{AppView, Screen};

/// What a Macro submission's lookup waits on before it reads: it goes on once the paired
/// [`MacroLookupHold`] is dropped.
pub(super) type LookupGate = Arc<Mutex<Receiver<()>>>;

/// Keeps every Macro submission's lookup waiting until it is dropped.
#[doc(hidden)]
pub struct MacroLookupHold {
    _release: Sender<()>,
}

impl AppView {
    pub(super) fn open_macros(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(library) = self.open_library(window, cx) {
            library.update(cx, |library, cx| library.browse_macros(window, cx));
        }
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
