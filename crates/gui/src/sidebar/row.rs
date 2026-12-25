//! One session row: the portrait (a group's first two overlapped), the title, the last message's
//! first line and age, and the row's context menu.

use adamantine_app::sessions_store::{ListedMember, SessionSummary};
use adamantine_core::character::CharacterId;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, KeyContext, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled, Window, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::{
    RENAME_ERROR_SELECTOR, RENAME_INPUT_SELECTOR, Sidebar, SidebarEvent, age_selector,
    member_portrait_selector, portrait_selector, preview_selector, row_selector, title_selector,
};
use crate::keyboard::{
    ActivateItem, DeleteSession, OpenContextMenu, ROW_MENU_CONTEXT, RenameSession,
    SESSION_ROW_CONTEXT,
};
use crate::portrait::{MonogramText, PORTRAIT_ASPECT, rounded_portrait};
use crate::row_menu::export_as;
use crate::theme;
use crate::theme::type_scale::{BASE_LINE_HEIGHT, SECONDARY_SIZE};

const ROW_PADDING: Pixels = px(8.);
const PORTRAIT_GAP: Pixels = px(10.);
const PORTRAIT_WIDTH: Pixels = px(32.);
/// Each of a group's two portraits, which stand in opposite corners of the room of one.
const MEMBER_PORTRAIT_WIDTH: Pixels = px(22.);
const TITLE_PREVIEW_GAP: Pixels = px(1.);
const RENAME_PADDING: Pixels = px(4.);
const RENAME_BORDER: Pixels = px(1.);
const PREVIEW_AGE_GAP: Pixels = px(6.);

/// The open row stands on `sidebar_accent`, so its text takes the accent's foreground.
fn row_text_colors(is_open: bool, cx: &Context<Sidebar>) -> (Hsla, Hsla) {
    let theme = cx.theme();
    if is_open {
        (
            theme.sidebar_accent_foreground,
            theme.sidebar_accent_foreground,
        )
    } else {
        (theme.foreground, theme.muted_foreground)
    }
}

/// The name field of a row being renamed: the title's own size, weight and line, so that the
/// row neither changes height nor changes what its name looks like. The field's tint and its
/// border, that of a focused field, stand outside the line, in margins that cancel them.
fn rename_field(input: &Entity<InputState>, cx: &Context<Sidebar>) -> Div {
    div()
        .debug_selector(|| RENAME_INPUT_SELECTOR.to_owned())
        .mx(-RENAME_PADDING)
        .my(-RENAME_BORDER)
        .px(RENAME_PADDING - RENAME_BORDER)
        .border(RENAME_BORDER)
        .border_color(cx.theme().ring)
        .rounded(cx.theme().radius)
        .bg(cx.theme().background)
        .child(
            // `Input::h` sizes only a multi-line editor's text area; the field's own box takes
            // `Styled::h`.
            Styled::h(
                Input::new(input)
                    .appearance(false)
                    .px_0()
                    .py_0()
                    .text_base()
                    .font_medium()
                    .line_height(BASE_LINE_HEIGHT)
                    .aria_label("Session name"),
                BASE_LINE_HEIGHT,
            ),
        )
}

/// Why the name typed in the row is not taken.
fn rename_error(cx: &App) -> Stateful<Div> {
    const ENTER_A_NAME: &str = "Enter a name";
    div()
        .id(RENAME_ERROR_SELECTOR)
        .debug_selector(|| RENAME_ERROR_SELECTOR.to_owned())
        .role(gpui::Role::Alert)
        .aria_label(ENTER_A_NAME)
        .text_color(cx.theme().danger)
        .child(ENTER_A_NAME)
}

/// The line under the title: `error`, or else the last message, and how old that is.
fn preview_line(summary: &SessionSummary, error: Option<Stateful<Div>>, color: Hsla) -> Div {
    let preview = || {
        let preview = summary.preview.clone()?;
        let selector = preview_selector(&summary.id);
        let shown = div().id("preview").debug_selector(move || selector);
        Some(shown.child(preview))
    };
    h_flex()
        .gap(PREVIEW_AGE_GAP)
        .justify_end()
        .text_size(SECONDARY_SIZE)
        .text_color(color)
        .children(
            error
                .or_else(preview)
                .map(|said| said.flex_1().min_w_0().truncate()),
        )
        .child(
            div()
                .debug_selector(|| age_selector(&summary.id))
                .flex_shrink_0()
                .whitespace_nowrap()
                .child(summary.age_label()),
        )
}

impl Sidebar {
    fn session_portrait(&self, summary: &SessionSummary, cx: &Context<Self>) -> Div {
        let portraits = match &summary.cast {
            Some(cast) => self.cast_portraits(&summary.id, cast, cx),
            None => {
                // A session with no character has no picture, so its own name gives the
                // monogram.
                let name = summary.character.as_deref().unwrap_or(&summary.name);
                self.row_portrait(name, summary.character_id.as_ref(), PORTRAIT_WIDTH, cx)
            }
        };
        portraits.debug_selector(|| portrait_selector(&summary.id))
    }

    fn row_portrait(
        &self,
        name: &str,
        character: Option<&CharacterId>,
        width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        rounded_portrait(
            name,
            character.and_then(|id| self.pictures.get(id).cloned()),
            width,
            cx.theme().radius,
            MonogramText {
                size: SECONDARY_SIZE,
                weight: FontWeight::SEMIBOLD,
            },
        )
    }

    /// The first two members' portraits, overlapped in the room of one.
    fn cast_portraits(
        &self,
        session_id: &str,
        [first, second]: &[ListedMember; 2],
        cx: &Context<Self>,
    ) -> Div {
        let member = |position: usize, member: &ListedMember| {
            let selector = member_portrait_selector(session_id, position);
            self.row_portrait(
                member.name.as_deref().unwrap_or_default(),
                Some(&member.id),
                MEMBER_PORTRAIT_WIDTH,
                cx,
            )
            .debug_selector(move || selector)
            .absolute()
        };
        div()
            .relative()
            .flex_shrink_0()
            .w(PORTRAIT_WIDTH)
            .h(PORTRAIT_WIDTH * PORTRAIT_ASPECT)
            .child(member(0, first).top_0().left_0())
            .child(
                member(1, second)
                    .bottom_0()
                    .right_0()
                    // Sets the portrait apart from the one under it.
                    .border_1()
                    .border_color(cx.theme().sidebar),
            )
    }

    /// Opens the context menu of the row of session `id` at `position`.
    fn open_row_menu(
        &mut self,
        id: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.row_focus.get(id) else {
            return;
        };
        window.focus(focus, cx);
        let sidebar = cx.weak_entity();
        let item =
            |label: &'static str,
             run: fn(&mut Sidebar, &str, &mut Window, &mut Context<Sidebar>)| {
                let sidebar = sidebar.clone();
                let id = id.to_owned();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    // A sidebar that is gone has no row left to act on.
                    sidebar
                        .update(cx, |sidebar, cx| run(sidebar, &id, window, cx))
                        .ok();
                })
            };
        let rename = item("Rename", Sidebar::begin_rename);
        let delete = item("Delete", Sidebar::request_delete);
        let has_branch_path = self
            .sessions
            .iter()
            .any(|session| session.id == id && session.has_branch_path);
        let export_target = id.to_owned();
        self.menu_row = Some(id.to_owned());
        self.row_menu.update(cx, |menu, cx| {
            menu.open_with(
                position,
                move |menu, window, cx| {
                    let export = has_branch_path.then_some(move |format, cx: &mut App| {
                        // A sidebar that is gone has no row left to export.
                        sidebar
                            .update(cx, |_, cx| {
                                cx.emit(SidebarEvent::Export {
                                    id: export_target.clone(),
                                    format,
                                });
                            })
                            .ok();
                    });
                    let export = export_as(export, window, cx);
                    menu.item(rename).item(export).item(delete)
                },
                window,
                cx,
            );
        });
        cx.notify();
    }

    /// Where a menu opened by key goes: the top left corner of the row of session `id`, or of
    /// the part of it that is not scrolled out above the list.
    fn row_menu_position(&self, id: &str) -> Option<Point<Pixels>> {
        let index = self.shown_sessions().position(|session| session.id == id)?;
        let child = self.first_session_child() + index;
        // The scroll handle keeps its children's bounds as laid out, before they are scrolled.
        let row = self.scroll.bounds_for_item(child)?.origin + self.scroll.offset();
        Some(point(row.x, row.y.max(self.scroll.bounds().top())))
    }

    pub(super) fn render_row(
        &self,
        summary: &SessionSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = summary.id.clone();
        let is_open = self.open.as_deref() == Some(id.as_str());
        let has_menu = self.menu_session(cx) == Some(id.as_str());
        let renaming = self.renaming.as_ref().filter(|renaming| renaming.id == id);
        let rename_input = renaming.map(|renaming| renaming.input.clone());
        let refused = renaming.is_some_and(|renaming| renaming.refused);
        let rename_error = refused.then(|| rename_error(cx));
        let menu_key_target = id.clone();
        let menu_click_target = id.clone();
        let click_target = id.clone();
        let element_id: ElementId = SharedString::from(format!("session-{id}")).into();
        let (title_color, preview_color) = row_text_colors(is_open, cx);

        let heading = match &rename_input {
            Some(input) => rename_field(input, cx).into_any_element(),
            None => div()
                .debug_selector(|| title_selector(&id))
                .truncate()
                .text_base()
                .font_medium()
                .line_height(BASE_LINE_HEIGHT)
                .text_color(title_color)
                .child(summary.name.clone())
                .into_any_element(),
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
            // A row being renamed leaves its keys to the name field.
            .when(rename_input.is_none(), |row| {
                let mut keys = KeyContext::default();
                keys.add(SESSION_ROW_CONTEXT);
                keys.add(ROW_MENU_CONTEXT);
                row.key_context(keys)
            })
            .track_focus(focus)
            .on_action(cx.listener(move |sidebar, _: &ActivateItem, _, cx| {
                sidebar.select(&activate_target, cx);
            }))
            .on_action(cx.listener(move |sidebar, _: &RenameSession, window, cx| {
                sidebar.begin_rename(&rename_key_target, window, cx);
            }))
            .on_action(cx.listener(move |sidebar, _: &DeleteSession, window, cx| {
                sidebar.request_delete(&delete_key_target, window, cx);
            }))
            .on_action(
                cx.listener(move |sidebar, _: &OpenContextMenu, window, cx| {
                    if let Some(position) = sidebar.row_menu_position(&menu_key_target) {
                        sidebar.open_row_menu(&menu_key_target, position, window, cx);
                    }
                }),
            )
            .debug_selector(|| row_selector(&id))
            .w_full()
            .flex()
            .items_center()
            .gap(PORTRAIT_GAP)
            .flex_shrink_0()
            .p(ROW_PADDING - theme::FOCUS_RING_WIDTH)
            .rounded(cx.theme().radius)
            // A row being renamed takes no hover: the pointer is there for its name field.
            .when(is_open || rename_input.is_none(), |row| {
                theme::selection_fill(row, is_open, cx.theme().sidebar_accent)
            })
            // The row the menu is for stays marked while the pointer is on the menu.
            .when(has_menu && !is_open, |row| {
                row.bg(theme::half_fill(cx.theme().sidebar_accent))
            })
            .map(|element| theme::focus_ring(element, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .when(rename_input.is_none(), |row| {
                row.cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |sidebar, event: &MouseDownEvent, window, cx| {
                            // The sidebar would otherwise take the focus back from the menu,
                            // as it does on any press inside it.
                            window.prevent_default();
                            cx.stop_propagation();
                            sidebar.open_row_menu(&menu_click_target, event.position, window, cx);
                        }),
                    )
                    .on_click(cx.listener(move |sidebar, event: &ClickEvent, window, cx| {
                        window.focus(&sidebar.row_focus[&click_target], cx);
                        if event.click_count() >= 2 {
                            sidebar.begin_rename(&click_target, window, cx);
                        } else {
                            sidebar.select(&click_target, cx);
                        }
                    }))
            })
            .child(self.session_portrait(summary, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(TITLE_PREVIEW_GAP)
                    .child(heading)
                    .child(preview_line(summary, rename_error, preview_color)),
            )
            .into_any_element()
    }
}
