//! The slim bar that reports what happened to the remembered device: a failed attempt to
//! remember it, or the confirmation that it was forgotten.

use gpui::{Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, h_flex};

use crate::app_view::AppView;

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
    let (background, foreground) = if notice.failed {
        (cx.theme().danger, cx.theme().danger_foreground)
    } else {
        (cx.theme().accent, cx.theme().accent_foreground)
    };
    h_flex()
        .debug_selector(|| NOTICE_SELECTOR.to_owned())
        .w_full()
        .gap_3()
        .px_4()
        .py_2()
        .items_center()
        .bg(background)
        .text_color(foreground)
        .child(div().flex_1().child(notice.text.clone()))
        .child(
            Button::new("device-notice-dismiss")
                .debug_selector(|| DISMISS_SELECTOR.to_owned())
                .label("Dismiss")
                .on_click(cx.listener(|view, _, _, cx| view.dismiss_device_notice(cx))),
        )
}
