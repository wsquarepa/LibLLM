use gpui::{
    Anchor, App, Context, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::notification::Notification;
use gpui_component::{Theme, WindowExt as _};

use super::AppView;

pub(crate) fn configure(cx: &mut App) {
    let settings = &mut Theme::global_mut(cx).notification;
    settings.placement = Anchor::TopRight;
    settings.width = px(360.);
}

pub(super) fn success(message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::success(message), cx);
}

pub(super) fn failure(
    title: &'static str,
    report: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let report = report.into();
    let notification = Notification::error(title).action(move |_, _, _| {
        let report = report.clone();
        Button::new("feedback-details")
            .debug_selector(|| "feedback-details".to_owned())
            .label("Details")
            .on_click(move |_, window, cx| show_report(title, report.clone(), window, cx))
    });
    window.push_notification(notification, cx);
}

pub(super) fn show_report(
    title: &'static str,
    report: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title).child(
            div()
                .id("feedback-report")
                .debug_selector(|| "feedback-report".to_owned())
                .max_h(px(320.))
                .overflow_y_scroll()
                .child(report.clone()),
        )
    });
}

pub(super) fn remembered_device_problem(
    message: String,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    let view = cx.weak_entity();
    let notification = Notification::warning(message).action(move |_, _, _| {
        let view = view.clone();
        Button::new("remembered-device-settings")
            .debug_selector(|| "remembered-device-settings".to_owned())
            .label("Open Settings")
            .on_click(move |_, window, cx| {
                view.update(cx, |view, cx| view.open_settings(window, cx))
                    .ok();
            })
    });
    window.push_notification(notification, cx);
}
