//! The slim bar that reports what happened to the remembered device: a failed attempt to
//! remember it, or the confirmation that it was forgotten.

use gpui::{Context, InteractiveElement as _, IntoElement};
use gpui_component::button::Button;

use crate::app_view::AppView;
use crate::notice_bar::{self, Tone};

/// Names the bar's root and its dismiss button so headless tests can find where they were laid
/// out. A no-op outside GPUI's test support.
pub const NOTICE_SELECTOR: &str = "device-notice";
pub const DISMISS_SELECTOR: &str = "device-notice-dismiss";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceNotice {
    pub text: String,
    /// A failure is drawn as a warning, anything else as information.
    pub failed: bool,
}

impl DeviceNotice {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            failed: false,
        }
    }

    pub fn failure(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            failed: true,
        }
    }
}

pub fn render(notice: &DeviceNotice, cx: &mut Context<AppView>) -> impl IntoElement {
    let dismiss = Button::new("device-notice-dismiss")
        .debug_selector(|| DISMISS_SELECTOR.to_owned())
        .label("Dismiss")
        .on_click(cx.listener(|view, _, _, cx| view.dismiss_device_notice(cx)));
    let tone = if notice.failed {
        Tone::Warning
    } else {
        Tone::Info
    };
    notice_bar::bar(NOTICE_SELECTOR, tone, notice.text.clone(), [dismiss], cx)
}
