//! Keeps the ages on screen current while nothing else redraws the window.

use std::time::Duration;

use gpui::{Context, Task, Window};

use super::AppView;

/// The finest step an age shows. A label can lag by up to this much, because the timer does not
/// follow when each session, search hit or backup point turns a minute older.
const FINEST_AGE_STEP: Duration = Duration::from_secs(60);

impl AppView {
    /// Redraws the active window every [`FINEST_AGE_STEP`] for as long as the task is kept.
    /// Session rows, search hits and backup points read the current time as they are drawn. An
    /// inactive window catches up when it is activated, which redraws it.
    pub(super) fn redraw_ages(window: &Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(FINEST_AGE_STEP).await;
                let redrawn = this.update_in(cx, |_, window, _| {
                    if window.is_window_active() {
                        window.refresh();
                    }
                });
                if redrawn.is_err() {
                    return;
                }
            }
        })
    }
}
