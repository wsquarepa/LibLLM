use gpui::{Context, Entity, Focusable as _, Pixels, Window, prelude::*, px};
use gpui_component::command::{Command, CommandState};
use gpui_component::{IndexPath, WindowExt as _};

use super::{AppView, Screen};
use crate::{palette, theme};

const PALETTE_WIDTH: Pixels = px(560.);

impl AppView {
    /// The command palette's state, while the palette is open.
    pub fn palette(&self) -> Option<&Entity<CommandState>> {
        self.palette.as_ref()
    }

    /// Opens the command palette over the main screen. It lists the same commands as the
    /// composer's autocomplete and runs the chosen one like a typed command.
    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || self.palette.is_some() {
            return;
        }
        let state = cx.new(|cx| CommandState::new(window, cx));
        let this = cx.weak_entity();
        let content = state.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let palette = content.clone();
            let chosen = this.clone();
            let closed = this.clone();
            dialog
                .w(PALETTE_WIDTH)
                .close_button(false)
                .content(move |body, window, cx| {
                    let chosen = chosen.clone();
                    body.child(
                        Command::new(&palette)
                            .map(|command| {
                                theme::focus_ring(
                                    command,
                                    palette.read(cx).focus_handle(cx).is_focused(window),
                                    cx,
                                )
                            })
                            .items(palette::items())
                            .placeholder("Type a command")
                            .on_confirm(move |index, window, cx| {
                                chosen
                                    .update(cx, |view, cx| view.run_palette_row(index, window, cx))
                                    .ok();
                            }),
                    )
                })
                .on_close(move |_, _, cx| {
                    closed.update(cx, |view, _| view.palette = None).ok();
                })
        });
        state.update(cx, |state, cx| state.focus(window, cx));
        self.palette = Some(state);
        cx.notify();
    }

    /// Closes the palette and runs the command of the confirmed row.
    fn run_palette_row(&mut self, index: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.close_dialog(cx);
        if let Some(command) = palette::command_at(index) {
            self.run_command(command, window, cx);
        }
    }
}
