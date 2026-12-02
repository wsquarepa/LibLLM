//! The bottom of the sidebar: the Settings gear and, while a newer release is on offer, the
//! update button with its popover.

use adamantine_app::update_check::NewerRelease;
use gpui::{
    Anchor, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::spinner::Spinner;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::{
    DISMISS_UPDATE_SELECTOR, OPEN_RELEASE_PAGE_SELECTOR, SETTINGS_BUTTON_SELECTOR,
    SETTINGS_SPINNER_SELECTOR, Sidebar, SidebarEvent, UPDATE_BUTTON_SELECTOR,
    UPDATE_POPOVER_SELECTOR,
};
use crate::dialog_controls::icon_button;

pub(super) struct UpdateOffer {
    release: NewerRelease,
    running_version: String,
}

impl Sidebar {
    pub(crate) fn offer_update(
        &mut self,
        release: NewerRelease,
        running_version: String,
        cx: &mut Context<Self>,
    ) {
        self.update = Some(UpdateOffer {
            release,
            running_version,
        });
        cx.notify();
    }

    /// Shows the spinner beside the gear while `working`, so a long data operation that goes on
    /// after Settings has closed stays in sight.
    pub(crate) fn set_working(&mut self, working: bool, cx: &mut Context<Self>) {
        self.working = working;
        cx.notify();
    }

    pub(super) fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let gear = icon_button("open-settings", IconName::Settings, "Settings")
            .tooltip("Settings")
            .track_focus(&self.settings_button_focus)
            .ghost()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenSettings)));
        h_flex()
            .w_full()
            .flex_shrink_0()
            .justify_between()
            .child(
                h_flex()
                    .items_center()
                    .child(
                        div()
                            .debug_selector(|| SETTINGS_BUTTON_SELECTOR.to_owned())
                            .child(gear),
                    )
                    .when(self.working, |gear| {
                        gear.child(
                            div()
                                .id(SETTINGS_SPINNER_SELECTOR)
                                .debug_selector(|| SETTINGS_SPINNER_SELECTOR.to_owned())
                                .role(Role::Status)
                                .aria_label("A data operation is running")
                                .child(Spinner::new().small()),
                        )
                    }),
            )
            .children(
                self.update
                    .as_ref()
                    .map(|update| self.update_popover(update, cx)),
            )
    }

    fn update_popover(&self, update: &UpdateOffer, cx: &mut Context<Self>) -> Popover {
        let summary = format!(
            "Adamantine Chat {} is available. You have {}.",
            update.release.version, update.running_version
        );
        let url = update.release.html_url.clone();
        let sidebar = cx.weak_entity();
        Popover::new(UPDATE_POPOVER_SELECTOR)
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new(UPDATE_BUTTON_SELECTOR)
                    .debug_selector(|| UPDATE_BUTTON_SELECTOR.to_owned())
                    .label("Update"),
            )
            .content(move |_, _, cx| {
                let url = url.clone();
                let sidebar = sidebar.clone();
                v_flex()
                    .debug_selector(|| UPDATE_POPOVER_SELECTOR.to_owned())
                    .max_w(px(320.))
                    .gap_3()
                    .child(div().child(summary.clone()))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new(DISMISS_UPDATE_SELECTOR)
                                    .debug_selector(|| DISMISS_UPDATE_SELECTOR.to_owned())
                                    .label("Dismiss")
                                    .on_click(cx.listener(move |state, _, window, cx| {
                                        state.dismiss(window, cx);
                                        sidebar.update(cx, Sidebar::dismiss_update).ok();
                                    })),
                            )
                            .child(
                                Button::new(OPEN_RELEASE_PAGE_SELECTOR)
                                    .debug_selector(|| OPEN_RELEASE_PAGE_SELECTOR.to_owned())
                                    .label("Open release page")
                                    .primary()
                                    .on_click(cx.listener(move |state, _, window, cx| {
                                        state.dismiss(window, cx);
                                        cx.open_url(&url);
                                    })),
                            ),
                    )
            })
    }

    fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        if let Some(offer) = self.update.take() {
            cx.emit(SidebarEvent::DismissUpdate(offer.release.version));
            cx.notify();
        }
    }
}
