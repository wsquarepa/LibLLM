//! One session row: the portrait, the title with the age of the last message beside it, and
//! that message's first line.

use adamantine_app::sessions_store::SessionSummary;
use gpui::{
    AnyElement, ClickEvent, Context, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::{
    RENAME_INPUT_SELECTOR, Sidebar, age_selector, portrait_selector, preview_selector,
    row_selector, title_selector,
};
use crate::keyboard::{ActivateItem, DeleteSession, RenameSession, SESSION_ROW_CONTEXT};
use crate::portrait::portrait;
use crate::theme;

const PORTRAIT_WIDTH: Pixels = px(32.);

fn title_line(summary: &SessionSummary, cx: &Context<Sidebar>) -> impl IntoElement + use<> {
    let id = &summary.id;
    h_flex()
        .gap_2()
        .child(
            div()
                .debug_selector(|| title_selector(id))
                .flex_1()
                .min_w_0()
                .truncate()
                .font_medium()
                .child(summary.name.clone()),
        )
        .child(
            div()
                .debug_selector(|| age_selector(id))
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(summary.age_label()),
        )
}

impl Sidebar {
    pub(super) fn render_row(
        &self,
        summary: &SessionSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = summary.id.clone();
        let is_open = self.open.as_deref() == Some(id.as_str());
        let rename_input = self
            .renaming
            .as_ref()
            .filter(|renaming| renaming.id == id)
            .map(|renaming| renaming.input.clone());
        let this = cx.entity().downgrade();
        let rename_target = id.clone();
        let delete_target = id.clone();
        let click_target = id.clone();
        let element_id: ElementId = SharedString::from(format!("session-{id}")).into();

        let heading = match &rename_input {
            Some(input) => div()
                .debug_selector(|| RENAME_INPUT_SELECTOR.to_owned())
                .child(Input::new(input).aria_label("Session name"))
                .into_any_element(),
            None => title_line(summary, cx).into_any_element(),
        };

        let focus = &self.row_focus[&id];
        let activate_target = id.clone();
        let rename_key_target = id.clone();
        let delete_key_target = id.clone();
        div()
            .id(element_id)
            .role(gpui::Role::ListItem)
            .aria_label(summary.name.clone())
            .aria_selected(is_open)
            .when(rename_input.is_none(), |row| {
                row.key_context(SESSION_ROW_CONTEXT)
            })
            .track_focus(focus)
            .tab_stop(true)
            .on_action(cx.listener(move |sidebar, _: &ActivateItem, _, cx| {
                sidebar.select(&activate_target, cx);
            }))
            .on_action(cx.listener(move |sidebar, _: &RenameSession, window, cx| {
                sidebar.begin_rename(&rename_key_target, window, cx);
            }))
            .on_action(cx.listener(move |sidebar, _: &DeleteSession, window, cx| {
                sidebar.request_delete(&delete_key_target, window, cx);
            }))
            .debug_selector(|| row_selector(&id))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .when(is_open, |row| {
                row.bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .when(rename_input.is_none(), |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |sidebar, event: &ClickEvent, window, cx| {
                        window.focus(&sidebar.row_focus[&click_target], cx);
                        if event.click_count() >= 2 {
                            sidebar.begin_rename(&click_target, window, cx);
                        } else {
                            sidebar.select(&click_target, cx);
                        }
                    }))
            })
            .child(
                portrait(
                    summary.character.as_deref().unwrap_or(&summary.name),
                    self.pictures.get(&id).cloned(),
                    PORTRAIT_WIDTH,
                )
                .debug_selector(|| portrait_selector(&id)),
            )
            .child(v_flex().flex_1().min_w_0().child(heading).children(
                summary.preview.clone().map(|preview| {
                    div()
                        .debug_selector(|| preview_selector(&id))
                        .text_xs()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(preview)
                }),
            ))
            .context_menu(move |menu, _, _| {
                let rename = {
                    let this = this.clone();
                    let id = rename_target.clone();
                    PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                        this.update(cx, |sidebar, cx| sidebar.begin_rename(&id, window, cx))
                            .ok();
                    })
                };
                let delete = {
                    let this = this.clone();
                    let id = delete_target.clone();
                    PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        this.update(cx, |sidebar, cx| sidebar.request_delete(&id, window, cx))
                            .ok();
                    })
                };
                menu.item(rename).item(delete)
            })
            .into_any_element()
    }
}
