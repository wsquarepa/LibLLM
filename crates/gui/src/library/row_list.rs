//! Focus, keyboard actions, virtualization and row styling for Library lists.

use std::rc::Rc;

use gpui::{
    Context, Div, FocusHandle, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString,
    Stateful, Window, div, point, prelude::*, px, size,
};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle, v_flex, v_virtual_list};
use uuid::Uuid;

use super::{DeleteItem, EMPTY_SELECTOR, Layout, Library, OpenCard, RenameItem, ShowItemMenu};
use crate::keyboard::{CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem};
use crate::theme;

type RenderRow = fn(&Library, usize, Layout, &Context<Library>) -> Option<Stateful<Div>>;
type RowAction = fn(&mut Library, Uuid, &mut Window, &mut Context<Library>);
type ShowMenu = fn(&mut Library, Uuid, Point<Pixels>, &mut Window, &mut Context<Library>);

pub(super) struct RowList<'a> {
    pub(super) id: &'static str,
    pub(super) rows_id: &'static str,
    pub(super) focus: &'a FocusHandle,
    pub(super) scroll: &'a VirtualListScrollHandle,
    pub(super) count: usize,
    pub(super) status: Option<SharedString>,
    pub(super) row_height: fn(&Library, usize) -> Pixels,
    pub(super) row: RenderRow,
    pub(super) selection: fn(&Library) -> Option<(usize, Uuid)>,
    pub(super) move_cursor: fn(&mut Library, CursorDirection, &mut Context<Library>),
    pub(super) open: fn(&mut Library, Layout, &mut Window, &mut Context<Library>),
    pub(super) rename: RowAction,
    pub(super) delete: RowAction,
    pub(super) show_menu: ShowMenu,
}

impl RowList<'_> {
    pub(super) fn render(
        self,
        library: &Library,
        width: Pixels,
        layout: Layout,
        cx: &Context<Library>,
    ) -> Stateful<Div> {
        let scroll = self.scroll.clone();
        let list = v_flex()
            .id(self.id)
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.focus.clone().tab_stop(self.count > 0))
            .role(Role::ListBox)
            .aria_label(library.kind.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |library, _: &PreviousItem, _, cx| {
                (self.move_cursor)(library, CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(move |library, _: &NextItem, _, cx| {
                (self.move_cursor)(library, CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                (self.open)(library, layout, window, cx);
            }))
            .on_action(cx.listener(move |library, _: &RenameItem, window, cx| {
                if let Some((_, id)) = (self.selection)(library) {
                    (self.rename)(library, id, window, cx);
                }
            }))
            .on_action(cx.listener(move |library, _: &DeleteItem, window, cx| {
                if let Some((_, id)) = (self.selection)(library) {
                    (self.delete)(library, id, window, cx);
                }
            }))
            .on_action(cx.listener(move |library, _: &ShowItemMenu, window, cx| {
                if let Some((position, id)) = (self.selection)(library) {
                    let scroll = scroll.base_handle();
                    let bounds = scroll.bounds();
                    let above: Pixels = (0..position)
                        .map(|index| (self.row_height)(library, index))
                        .fold(px(0.), |total, height| total + height);
                    let top = bounds.top() + scroll.offset().y + above;
                    let at = point(bounds.left(), top.max(bounds.top()));
                    (self.show_menu)(library, id, at, window, cx);
                }
            }));

        if let Some(status) = self.status {
            return list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        }
        let sizes = (0..self.count)
            .map(|position| size(width, (self.row_height)(library, position)))
            .collect();
        list.child(
            v_virtual_list(
                cx.entity(),
                self.rows_id,
                Rc::new(sizes),
                move |library, visible, _, cx| {
                    visible
                        .filter_map(|position| (self.row)(library, position, layout, cx))
                        .collect()
                },
            )
            .track_scroll(self.scroll),
        )
    }
}

pub(super) fn row_frame(
    selector: String,
    name: String,
    height: Pixels,
    selected: bool,
    id: Uuid,
    show_menu: ShowMenu,
    cx: &Context<Library>,
) -> Stateful<Div> {
    v_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::ListBoxOption)
        .aria_label(name)
        .aria_selected(selected)
        .w_full()
        .h(height)
        .px_2()
        .justify_center()
        .rounded(cx.theme().radius)
        .cursor_pointer()
        .map(|row| theme::focus_ring(row, selected, cx))
        .when(selected, |row| row.bg(cx.theme().accent))
        .hover(|row| row.bg(cx.theme().accent))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                // A press inside the list would otherwise take focus back from its menu.
                window.prevent_default();
                cx.stop_propagation();
                show_menu(library, id, event.position, window, cx);
            }),
        )
}

/// Builds items for the same row without keeping the Library alive.
pub(super) fn menu_item(
    id: Uuid,
    cx: &Context<Library>,
) -> impl Fn(&'static str, RowAction) -> PopupMenuItem + use<> {
    let library = cx.weak_entity();
    move |label, run| {
        let library = library.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            library
                .update(cx, |library, cx| run(library, id, window, cx))
                .ok();
        })
    }
}
