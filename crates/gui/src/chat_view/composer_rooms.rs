//! The rooms around the composer that scroll when what they hold is more than they show: the
//! files of the draft, the refused ones on the start screen, and the names of the "Who speaks
//! next?" banner. Each shows what takes the keyboard focus in it, and a new refusal.

use gpui::{App, Bounds, Context, FocusHandle, Pixels, ScrollHandle, Window};

use super::ChatView;
use crate::dialog_controls::scroll_to_drawn;

#[derive(Default)]
pub(super) struct ComposerRooms {
    /// The files of the draft, and the refused ones under them where the card shows those.
    pub(super) files: ScrollHandle,
    /// What the start screen says over its headline, the refused files last.
    pub(super) said: ScrollHandle,
    /// The names of the "Who speaks next?" banner.
    pub(super) choices: ScrollHandle,
    /// The focus of each refusal line's Dismiss, in the order of the lines.
    pub(super) refusal_focus: Vec<FocusHandle>,
    /// The focus of each button of the "Who speaks next?" banner, in their order.
    pub(super) choice_focus: Vec<FocusHandle>,
    /// What was last scrolled into view for having the focus, so that it is done once.
    revealed: Option<FocusHandle>,
    seen_refusals: usize,
    /// Whether a refusal that came while files are read is to be shown again once they are.
    refused_while_reading: bool,
}

impl ChatView {
    /// Gives each refusal line the focus of its Dismiss, and keeps a new one in view, so that it
    /// is not below the edge of its room.
    pub(super) fn keep_up_with_refusals(&mut self, cx: &mut Context<Self>) {
        let start = self.on_start_screen();
        let refused = self.attachments.refusals().len();
        let rooms = &mut self.rooms;
        rooms
            .refusal_focus
            .resize_with(refused, || cx.focus_handle().tab_stop(true));
        let grew = refused > rooms.seen_refusals;
        rooms.seen_refusals = refused;
        // A file still being read changes its width, which can move the lines under it.
        let is_reading = self.attachments.is_reading();
        if grew || rooms.refused_while_reading && !is_reading {
            let room = if start { &rooms.said } else { &rooms.files };
            room.scroll_to_bottom();
        }
        rooms.refused_while_reading = is_reading && (grew || rooms.refused_while_reading);
    }

    /// Scrolls `scroll` to show the one of `handles` that takes the focus, once as it takes it,
    /// given where the elements they belong to are drawn, in the order of `handles`.
    pub(super) fn reveal_focused(
        &self,
        handles: Vec<FocusHandle>,
        scroll: ScrollHandle,
        cx: &Context<Self>,
    ) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let view = cx.entity();
        let revealed = self.rooms.revealed.clone();
        move |drawn, window, cx| {
            let focused = handles.iter().position(|handle| handle.is_focused(window));
            let taken = focused.map(|index| handles[index].clone());
            let unchanged = match &taken {
                Some(_) => taken == revealed,
                // What was revealed in another room is for that room to forget.
                None => !revealed.as_ref().is_some_and(|it| handles.contains(it)),
            };
            if unchanged {
                return;
            }
            if let Some(place) = focused.and_then(|index| drawn.get(index)) {
                scroll_to_drawn(&scroll, *place);
            }
            let view = view.clone();
            window.defer(cx, move |_, cx| {
                view.update(cx, |view, cx| {
                    view.rooms.revealed = taken;
                    cx.notify();
                });
            });
        }
    }
}
