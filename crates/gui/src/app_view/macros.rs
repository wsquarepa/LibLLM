//! Reads and expands the Macro submitted from the composer on the database worker.

use adamantine_app::macros;
use adamantine_core::macros::expand;
use gpui::{Context, Window};

use super::worker::{DATABASE_CLOSED, read_database};
use super::{AppView, Screen};

impl AppView {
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

    /// Whether the composer's submitted Macro is still being read and expanded.
    #[doc(hidden)]
    pub fn macro_busy(&self) -> bool {
        self.macro_reading.is_some()
    }
}
