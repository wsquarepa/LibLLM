//! How a Copy button confirms a copy, in ADR-0012's inline channel: its icon becomes a check
//! for a while, and a screen reader hears "Copied".

use std::time::Duration;

use gpui::{Div, InteractiveElement as _, Role, Stateful, StatefulInteractiveElement as _, div};
use gpui_kit_assets::IconName;

/// Names the "Copied" announcement, drawn only while a Copy button shows its check.
pub const COPIED_SELECTOR: &str = "copied";

/// How long a Copy button shows its check after a copy.
pub(crate) const COPIED_FOR: Duration = Duration::from_secs(2);

const COPIED: &str = "Copied";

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
