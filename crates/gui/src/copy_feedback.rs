//! How a Copy button confirms a copy, in ADR-0012's inline channel: its icon becomes a check
//! for a while, and a screen reader hears "Copied".

use std::time::Duration;

use gpui::{
    ClipboardItem, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Task, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::button::Button;
use gpui_component::h_flex;
use gpui_kit_assets::IconName;

/// Names the "Copied" announcement, drawn only while a Copy button shows its check.
pub const COPIED_SELECTOR: &str = "copied";

/// Names a code block's Copy button while it shows.
pub const SHOWN_CODE_COPY_SELECTOR: &str = "shown-code-copy";

/// Names the header of the code block that starts at byte `start` of the rendered markdown.
pub fn code_block_header_selector(start: usize) -> String {
    format!("code-block-header-{start}")
}

/// Names the language in the header of the code block that starts at byte `start` of the
/// rendered markdown. A block whose fence names no language has none.
pub fn code_block_language_selector(start: usize) -> String {
    format!("code-block-language-{start}")
}

/// How long a Copy button shows its check after a copy.
const COPIED_FOR: Duration = Duration::from_secs(2);

const COPIED: &str = "Copied";
const COPY: &str = "Copy";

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

/// Whether a Copy button is confirming a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyState {
    Idle,
    Confirming,
}

impl CopyState {
    /// The state of the Copy that `copied` names, given the Copy that is confirming.
    pub(crate) fn of<K: PartialEq>(copied: Option<&K>, copy: &K) -> Self {
        if copied == Some(copy) {
            Self::Confirming
        } else {
            Self::Idle
        }
    }

    /// The icon of a Copy button in this state, a check while it confirms a copy.
    pub(crate) fn icon(self) -> IconName {
        match self {
            Self::Idle => IconName::Copy,
            Self::Confirming => IconName::Check,
        }
    }
}

/// A dialog's "Copy": the button that puts its text on the clipboard and shows its check. It is a
/// view of its own, because a dialog is rebuilt from what is given to it and keeps no state.
pub(crate) struct CopyTextButton {
    selector: &'static str,
    text: SharedString,
    copied: Option<Confirmation<()>>,
}

impl CopyTextButton {
    /// The button named `selector` that copies `text`.
    pub(crate) fn new(selector: &'static str, text: SharedString) -> Self {
        Self {
            selector,
            text,
            copied: None,
        }
    }
}

impl Render for CopyTextButton {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selector = self.selector;
        let state = CopyState::of(self.copied.as_ref().map(|copied| &copied.copy), &());
        h_flex()
            .debug_selector(|| selector.to_owned())
            .child(
                Button::new(selector)
                    .icon(state.icon())
                    .label(COPY)
                    .on_click(cx.listener(|button, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(button.text.to_string()));
                        confirm(button, |button| &mut button.copied, (), cx);
                    })),
            )
            .when(state == CopyState::Confirming, |button| {
                button.child(copied_status())
            })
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
