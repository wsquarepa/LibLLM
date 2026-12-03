//! How a Copy button confirms a copy, in ADR-0012's inline channel: its icon becomes a check
//! for a while, and a screen reader hears "Copied".

use std::time::Duration;

use gpui::{
    Context, Div, InteractiveElement as _, Role, Stateful, StatefulInteractiveElement as _, Task,
    div,
};
use gpui_kit_assets::IconName;

/// Names the "Copied" announcement, drawn only while a Copy button shows its check.
pub const COPIED_SELECTOR: &str = "copied";

/// Names a code block's Copy button while it shows.
pub const SHOWN_CODE_COPY_SELECTOR: &str = "shown-code-copy";

/// How long a Copy button shows its check after a copy.
const COPIED_FOR: Duration = Duration::from_secs(2);

const COPIED: &str = "Copied";

/// A copy a Copy button is confirming: `copy` names the button, which shows its check until the
/// timer this holds runs out.
pub(crate) struct Confirmation<K> {
    pub(crate) copy: K,
    _clears: Task<()>,
}

/// Shows the check on the Copy that `copy` names for [`COPIED_FOR`], keeping the confirmation in
/// the slot of `view` that `slot` picks. A newer copy replaces the one there and cancels its
/// timer.
pub(crate) fn confirm<V: 'static, K: 'static>(
    view: &mut V,
    slot: fn(&mut V) -> &mut Option<Confirmation<K>>,
    copy: K,
    cx: &mut Context<V>,
) {
    let clears = cx.spawn(async move |view, cx| {
        cx.background_executor().timer(COPIED_FOR).await;
        // A view that is gone shows no check.
        view.update(cx, |view, cx| {
            *slot(view) = None;
            cx.notify();
        })
        .ok();
    });
    *slot(view) = Some(Confirmation {
        copy,
        _clears: clears,
    });
    cx.notify();
}

/// The icon of a Copy button, a check while it confirms a copy.
pub(crate) fn copy_icon(copied: bool) -> IconName {
    if copied {
        IconName::Check
    } else {
        IconName::Copy
    }
}

/// The live region that announces "Copied", drawn beside the button that copied for as long as
/// it shows its check. It takes no room.
pub(crate) fn copied_status() -> Stateful<Div> {
    div()
        .id(COPIED_SELECTOR)
        .role(Role::Status)
        .aria_label(COPIED)
        .debug_selector(|| COPIED_SELECTOR.to_owned())
}
