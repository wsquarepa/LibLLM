//! A Library kind shown as a row list: what it holds (the stored objects in name order, the rows
//! the filter keeps, the keyboard cursor, the row being renamed and the row menu), and the list,
//! its rows and their keys and menu, drawn the same way for every such kind.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, MouseButton, MouseDownEvent,
    Pixels, Point, Role, ScrollStrategy, SharedString, Stateful, Subscription, Window, div, point,
    prelude::*, px, size,
};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle, v_flex, v_virtual_list};
use uuid::Uuid;

use super::{DeleteItem, EMPTY_SELECTOR, Layout, Library, OpenCard, RenameItem, ShowItemMenu};
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::row_menu::RowMenu;
use crate::theme;

const ROW_HEIGHT: Pixels = px(52.);
/// A row being renamed makes room for why the new name was refused.
const REFUSED_ROW_HEIGHT: Pixels = px(88.);

/// An object a row list shows.
pub(super) trait ListedRow {
    fn id(&self) -> Uuid;
    fn name(&self) -> &str;
}

pub(super) struct Renaming {
    pub(super) id: Uuid,
    pub(super) input: Entity<InputState>,
    pub(super) error: Option<SharedString>,
    _enter_subscription: Subscription,
}

pub(super) struct RowList<T> {
    /// `None` until the stored objects have been read.
    pub(super) listed: Option<Result<Vec<T>, String>>,
    /// Positions in the listed objects of those the filter keeps.
    pub(super) filtered: Vec<usize>,
    /// The selected row's position in `filtered`.
    pub(super) cursor: Option<usize>,
    pub(super) query: String,
    pub(super) focus: FocusHandle,
    pub(super) scroll: VirtualListScrollHandle,
    pub(super) renaming: Option<Renaming>,
    pub(super) row_menu: Entity<RowMenu>,
    /// The object the row menu was last opened for.
    pub(super) menu_row: Option<Uuid>,
    /// Why the last action on the selected row did nothing.
    pub(super) note: Option<SharedString>,
}

impl<T: ListedRow> RowList<T> {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            listed: None,
            filtered: Vec::new(),
            cursor: None,
            query: String::new(),
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            renaming: None,
            row_menu: cx.new(|_| RowMenu::default()),
            menu_row: None,
            note: None,
        }
    }

    fn all(&self) -> &[T] {
        match &self.listed {
            Some(Ok(rows)) => rows,
            _ => &[],
        }
    }

    /// How many objects are stored, once they have been read.
    pub(super) fn count(&self) -> Option<usize> {
        let rows = self.listed.as_ref()?.as_ref().ok()?;
        Some(rows.len())
    }

    /// Where the cursor starts: on the first row the filter keeps.
    fn first(&self) -> Option<usize> {
        (!self.filtered.is_empty()).then_some(0)
    }

    pub(super) fn get(&self, id: Uuid) -> Option<&T> {
        self.all().iter().find(|row| row.id() == id)
    }

    fn at(&self, position: usize) -> Option<&T> {
        self.all().get(*self.filtered.get(position)?)
    }

    pub(super) fn selected(&self) -> Option<&T> {
        self.at(self.cursor?)
    }

    /// Every stored object, whatever the filter keeps.
    pub(super) fn shown_all(&self) -> impl Iterator<Item = &T> {
        self.all().iter()
    }

    /// The objects the filter keeps, in order.
    pub(super) fn shown(&self) -> impl Iterator<Item = &T> {
        (0..self.filtered.len()).filter_map(|position| self.at(position))
    }

    /// Ends whatever was in progress on a row.
    pub(super) fn settle(&mut self, cx: &mut App) {
        self.renaming = None;
        self.row_menu.update(cx, |menu, cx| menu.close(cx));
        self.note = None;
    }

    pub(super) fn refilter(&mut self) {
        let query = self.query.to_lowercase();
        self.filtered = self
            .all()
            .iter()
            .enumerate()
            .filter(|(_, row)| row.name().to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
    }

    fn position_of(&self, id: Uuid) -> Option<usize> {
        (0..self.filtered.len())
            .find(|position| self.at(*position).is_some_and(|row| row.id() == id))
    }

    /// Puts the cursor on the row `id`, or on the first row when the filter hides it.
    pub(super) fn select_id(&mut self, id: Uuid) {
        self.select(self.position_of(id).or_else(|| self.first()));
    }

    pub(super) fn select(&mut self, position: Option<usize>) {
        if self.cursor != position {
            self.cursor = position;
            self.note = None;
        }
        if let Some(position) = position {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
    }

    /// Shows `listed`, or why it could not be read, and keeps the selection. If the selected
    /// object was removed, the cursor stays at its former position, clamped to the list.
    pub(super) fn show(&mut self, listed: anyhow::Result<Vec<T>>) {
        let selected = self.selected().map(ListedRow::id);
        let previous_position = self.cursor.unwrap_or(0);
        self.listed = Some(listed.map_err(|error| format!("{error:#}")));
        self.refilter();
        let position = selected.and_then(|id| self.position_of(id));
        self.cursor = position.or_else(|| {
            let last = self.filtered.len().checked_sub(1)?;
            if selected.is_some_and(|id| self.get(id).is_none()) {
                Some(previous_position.min(last))
            } else {
                Some(0)
            }
        });
    }

    /// Lists what `query` keeps, with the cursor on the first of them.
    pub(super) fn filter(&mut self, query: String, cx: &mut App) {
        self.settle(cx);
        self.query = query;
        self.refilter();
        self.cursor = self.first();
        self.scroll.base_handle().set_offset(Point::default());
    }

    fn row_height(&self, position: usize) -> Pixels {
        let refused = self.renaming.as_ref().is_some_and(|renaming| {
            renaming.error.is_some() && self.at(position).is_some_and(|row| row.id() == renaming.id)
        });
        if refused {
            REFUSED_ROW_HEIGHT
        } else {
            ROW_HEIGHT
        }
    }

    /// The line the list shows instead of rows. `kind` names what is stored, as in "the
    /// sampling presets".
    pub(super) fn status(&self, kind: &str) -> Option<SharedString> {
        match &self.listed {
            None => Some("Loading the Library\u{2026}".into()),
            Some(Err(error)) => Some(format!("The {kind} could not be read: {error}").into()),
            Some(Ok(_)) if self.filtered.is_empty() => Some("No matches".into()),
            Some(Ok(_)) => None,
        }
    }

    /// Replaces the name of the row `id` with an input holding it and focuses it. `committed`
    /// runs when Enter is pressed in it. Returns whether the rename began.
    pub(super) fn begin_rename(
        &mut self,
        id: Uuid,
        committed: fn(&mut Library, &mut Context<Library>),
        window: &mut Window,
        cx: &mut Context<Library>,
    ) -> bool {
        if self
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return false;
        }
        let Some(name) = self.get(id).map(|row| row.name().to_owned()) else {
            return false;
        };
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        let enter_subscription = cx.subscribe(&input, move |library, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                committed(library, cx);
            }
        });
        self.settle(cx);
        self.select_id(id);
        self.renaming = Some(Renaming {
            id,
            input,
            error: None,
            _enter_subscription: enter_subscription,
        });
        true
    }

    /// The row being renamed and the name typed into it.
    pub(super) fn typed_name(&self, cx: &App) -> Option<(Uuid, String)> {
        let renaming = self.renaming.as_ref()?;
        Some((renaming.id, renaming.input.read(cx).value().to_string()))
    }

    /// Ends the rename, accepted or cancelled, giving the list the focus back. Returns whether
    /// one was under way.
    fn end_rename(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.renaming.take().is_some() {
            window.focus(&self.focus, cx);
            return true;
        }
        false
    }

    /// Shows why the name typed was refused. Returns whether a rename was under way.
    pub(super) fn fail_rename(&mut self, message: String) -> bool {
        match &mut self.renaming {
            Some(renaming) => {
                renaming.error = Some(message.into());
                true
            }
            None => false,
        }
    }

    /// Whether the row menu is open for an object no longer listed.
    pub(super) fn menu_orphaned(&self, cx: &App) -> bool {
        let listed = self
            .menu_row
            .is_some_and(|id| self.position_of(id).is_some());
        !listed && self.row_menu.read(cx).is_open()
    }

    /// The object whose row menu is open.
    pub(super) fn open_menu(&self, cx: &App) -> Option<Uuid> {
        self.menu_row.filter(|_| self.row_menu.read(cx).is_open())
    }

    /// Where a menu opened by key goes: the top left corner of the row at `position`, or of the
    /// part of it that is not scrolled out above the list.
    fn menu_position(&self, position: usize) -> Point<Pixels> {
        let scroll = self.scroll.base_handle();
        let list = scroll.bounds();
        let above = (0..position)
            .map(|above| self.row_height(above))
            .fold(px(0.), |total, height| total + height);
        let top = list.top() + scroll.offset().y + above;
        point(list.left(), top.max(list.top()))
    }
}

/// What a Library action on a row does, given the row's object.
pub(super) type RowAction = fn(&mut Library, Uuid, &mut Window, &mut Context<Library>);

/// One entry of a row's context menu.
pub(super) struct MenuEntry {
    pub(super) label: &'static str,
    pub(super) run: RowAction,
    pub(super) disabled: bool,
}

impl MenuEntry {
    pub(super) fn new(label: &'static str, run: RowAction) -> Self {
        Self {
            label,
            run,
            disabled: false,
        }
    }
}

/// How one kind's row list is drawn and what its keys, clicks and menu do.
pub(super) struct RowKind<T: 'static> {
    pub(super) list_id: &'static str,
    pub(super) rows_id: &'static str,
    /// What the kind stores, as in "The sampling presets could not be read".
    pub(super) stored: &'static str,
    pub(super) rename_error_selector: &'static str,
    pub(super) rows: fn(&Library) -> &RowList<T>,
    pub(super) rows_mut: fn(&mut Library) -> &mut RowList<T>,
    pub(super) row_selector: fn(Uuid) -> String,
    pub(super) row_label: fn(&T) -> String,
    /// The muted line under the name.
    pub(super) summary: fn(&T) -> String,
    /// Enter on the list.
    pub(super) open: fn(&mut Library, Layout, &mut Window, &mut Context<Library>),
    /// What a click with this click count does after it selected the row.
    pub(super) clicked: fn(&mut Library, Uuid, usize, Layout, &mut Window, &mut Context<Library>),
    pub(super) rename: RowAction,
    pub(super) delete: RowAction,
    /// The row's context menu, top to bottom.
    pub(super) menu: fn(Uuid) -> Vec<MenuEntry>,
}

impl Library {
    /// Ends the rename in `kind`'s list, accepted or cancelled, giving the list the focus back.
    pub(super) fn end_row_rename<T: ListedRow>(
        &mut self,
        kind: &'static RowKind<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (kind.rows_mut)(self).end_rename(window, cx) {
            cx.notify();
        }
    }

    fn move_row_cursor<T: ListedRow>(
        &mut self,
        kind: &'static RowKind<T>,
        direction: CursorDirection,
        cx: &mut Context<Self>,
    ) {
        let rows = (kind.rows_mut)(self);
        if rows.renaming.is_some() {
            cx.propagate();
            return;
        }
        if let Some(position) = cursor_index(rows.cursor, rows.filtered.len(), direction) {
            rows.select(Some(position));
            cx.notify();
        }
    }

    fn click_row<T: ListedRow>(
        &mut self,
        kind: &'static RowKind<T>,
        id: Uuid,
        click_count: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = (kind.rows_mut)(self);
        if rows
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return;
        }
        rows.renaming = None;
        rows.select_id(id);
        window.focus(&rows.focus, cx);
        cx.notify();
        (kind.clicked)(self, id, click_count, layout, window, cx);
    }

    pub(super) fn show_row_menu<T: ListedRow>(
        &mut self,
        kind: &'static RowKind<T>,
        id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = cx.weak_entity();
        let items = (kind.menu)(id)
            .into_iter()
            .map(|entry| {
                let library = library.clone();
                let run = entry.run;
                PopupMenuItem::new(entry.label)
                    .disabled(entry.disabled)
                    .on_click(move |_, window, cx| {
                        library
                            .update(cx, |library, cx| run(library, id, window, cx))
                            .ok();
                    })
            })
            .collect();
        let rows = (kind.rows_mut)(self);
        rows.settle(cx);
        rows.select_id(id);
        window.focus(&rows.focus, cx);
        rows.menu_row = Some(id);
        rows.row_menu
            .update(cx, |menu, cx| menu.open(position, items, window, cx));
        cx.notify();
    }

    /// `kind`'s list in a column `width` wide: its rows, or the line that stands for them.
    pub(super) fn row_list<T: ListedRow>(
        &self,
        kind: &'static RowKind<T>,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Stateful<gpui::Div> {
        let rows = (kind.rows)(self);
        let count = rows.filtered.len();
        let list = v_flex()
            .id(kind.list_id)
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&rows.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label(self.kind.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |library, _: &PreviousItem, _, cx| {
                library.move_row_cursor(kind, CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(move |library, _: &NextItem, _, cx| {
                library.move_row_cursor(kind, CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                (kind.open)(library, layout, window, cx);
            }))
            .on_action(cx.listener(move |library, _: &RenameItem, window, cx| {
                if let Some(id) = (kind.rows)(library).selected().map(ListedRow::id) {
                    (kind.rename)(library, id, window, cx);
                }
            }))
            .on_action(cx.listener(move |library, _: &DeleteItem, window, cx| {
                if let Some(id) = (kind.rows)(library).selected().map(ListedRow::id) {
                    (kind.delete)(library, id, window, cx);
                }
            }))
            .on_action(cx.listener(move |library, _: &ShowItemMenu, window, cx| {
                let rows = (kind.rows)(library);
                if let Some(position) = rows.cursor
                    && let Some(id) = rows.selected().map(ListedRow::id)
                {
                    let at = rows.menu_position(position);
                    library.show_row_menu(kind, id, at, window, cx);
                }
            }));

        if let Some(status) = rows.status(kind.stored) {
            return list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        }

        let sizes = (0..count)
            .map(|position| size(width, rows.row_height(position)))
            .collect();
        list.child(
            v_virtual_list(
                cx.entity(),
                kind.rows_id,
                Rc::new(sizes),
                move |library, visible, _, cx| {
                    visible
                        .filter_map(|position| library.list_row(kind, position, layout, cx))
                        .collect()
                },
            )
            .track_scroll(&rows.scroll),
        )
    }

    fn list_row<T: ListedRow>(
        &self,
        kind: &'static RowKind<T>,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<gpui::Div>> {
        let rows = (kind.rows)(self);
        let object = rows.at(position)?;
        let id = object.id();
        let selected = rows.cursor == Some(position);
        let renaming = rows.renaming.as_ref().filter(|renaming| renaming.id == id);
        let selector = (kind.row_selector)(id);
        let name = match renaming {
            Some(renaming) => div()
                .capture_action(cx.listener(move |library, _: &Escape, window, cx| {
                    library.end_row_rename(kind, window, cx);
                    cx.stop_propagation();
                }))
                .child(Input::new(&renaming.input).aria_label("New name"))
                .into_any_element(),
            None => div()
                .truncate()
                .child(object.name().to_owned())
                .into_any_element(),
        };
        let error = renaming.and_then(|renaming| renaming.error.clone());
        let rename_error = kind.rename_error_selector;
        Some(
            v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label((kind.row_label)(object))
                .aria_selected(selected)
                .w_full()
                .h(rows.row_height(position))
                .px_2()
                .justify_center()
                .rounded(cx.theme().radius)
                .cursor_pointer()
                .map(|row| theme::focus_ring(row, selected, cx))
                .when(selected, |row| row.bg(cx.theme().accent))
                .hover(|row| row.bg(cx.theme().accent))
                .child(name)
                .when(renaming.is_none(), |row| {
                    row.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child((kind.summary)(object)),
                    )
                })
                .when_some(error, |row, error| {
                    row.child(
                        div()
                            .id(rename_error)
                            .debug_selector(move || rename_error.to_owned())
                            .role(Role::Alert)
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(error),
                    )
                })
                .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                    library.click_row(kind, id, event.click_count(), layout, window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                        // The list would otherwise take the focus back from the menu, as it
                        // does on any press inside it.
                        window.prevent_default();
                        cx.stop_propagation();
                        library.show_row_menu(kind, id, event.position, window, cx);
                    }),
                ),
        )
    }
}
