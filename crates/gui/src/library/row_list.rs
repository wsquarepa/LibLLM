//! Library row lists, whatever kind they list. [`RowList`] keeps a list's state: the stored
//! objects, the ones the name filter keeps, the keyboard cursor among them, and the row whose
//! context menu is open. [`RowListView`] draws a list as a virtualized list box with the
//! Library's row keys, and [`row_frame`] draws one of its rows.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, MouseButton, MouseDownEvent, Pixels,
    Point, Role, ScrollStrategy, SharedString, Stateful, Window, div, point, prelude::*, px, size,
};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle, v_flex, v_virtual_list};
use uuid::Uuid;

use super::{
    DeleteItem, EMPTY_SELECTOR, Layout, Library, OpenCard, RenameItem, ShowItemMenu, name_matches,
};
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::row_menu::RowMenu;
use crate::theme;

/// What a row menu entry runs on the Library for the row it was opened on.
pub(super) type RowAction = fn(&mut Library, Uuid, &mut Window, &mut Context<Library>);
type RenderRow = fn(&Library, usize, Layout, &Context<Library>) -> Option<Stateful<Div>>;
type ShowMenu = fn(&mut Library, Uuid, Point<Pixels>, &mut Window, &mut Context<Library>);

/// An object a row list shows: what names its row, and what the filter matches.
pub(super) trait Row {
    fn id(&self) -> Uuid;
    fn name(&self) -> &str;
}

pub(super) struct RowList<T> {
    /// `None` until the stored objects have been read.
    listed: Option<Result<Vec<T>, String>>,
    /// Positions in the listed objects of those the filter keeps.
    filtered: Vec<usize>,
    /// The selected row's position in `filtered`.
    pub(super) cursor: Option<usize>,
    query: String,
    pub(super) focus: FocusHandle,
    pub(super) scroll: VirtualListScrollHandle,
    pub(super) row_menu: Entity<RowMenu>,
    /// The object the row menu was last opened for.
    menu_row: Option<Uuid>,
}

impl<T: Row> RowList<T> {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            listed: None,
            filtered: Vec::new(),
            cursor: None,
            query: String::new(),
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            row_menu: cx.new(|_| RowMenu::default()),
            menu_row: None,
        }
    }

    /// Every stored object in its stored order, whatever the filter hides.
    pub(super) fn all(&self) -> &[T] {
        match &self.listed {
            Some(Ok(listed)) => listed,
            _ => &[],
        }
    }

    /// How many objects are stored, once they have been read.
    pub(super) fn count(&self) -> Option<usize> {
        let listed = self.listed.as_ref()?.as_ref().ok()?;
        Some(listed.len())
    }

    /// How many rows the filter keeps.
    pub(super) fn shown_count(&self) -> usize {
        self.filtered.len()
    }

    /// The rows the filter keeps, in order.
    pub(super) fn shown(&self) -> impl Iterator<Item = &T> {
        (0..self.filtered.len()).filter_map(|position| self.at(position))
    }

    pub(super) fn get(&self, id: Uuid) -> Option<&T> {
        self.all().iter().find(|row| row.id() == id)
    }

    pub(super) fn get_mut(&mut self, id: Uuid) -> Option<&mut T> {
        match &mut self.listed {
            Some(Ok(listed)) => listed.iter_mut().find(|row| row.id() == id),
            _ => None,
        }
    }

    /// The object of the row at `position` among those the filter keeps.
    pub(super) fn at(&self, position: usize) -> Option<&T> {
        self.all().get(*self.filtered.get(position)?)
    }

    pub(super) fn selected(&self) -> Option<&T> {
        self.at(self.cursor?)
    }

    fn first(&self) -> Option<usize> {
        (!self.filtered.is_empty()).then_some(0)
    }

    pub(super) fn position_of(&self, id: Uuid) -> Option<usize> {
        (0..self.filtered.len())
            .find(|position| self.at(*position).is_some_and(|row| row.id() == id))
    }

    fn refilter(&mut self) {
        self.filtered = self
            .all()
            .iter()
            .enumerate()
            .filter(|(_, row)| name_matches(row.name(), &self.query))
            .map(|(index, _)| index)
            .collect();
    }

    /// Shows `listed`, or why it could not be read, and keeps the selection. If the selected
    /// object was removed, the cursor stays at its former position, clamped to the list.
    pub(super) fn relist(&mut self, listed: Result<Vec<T>, String>) {
        let selected = self.selected().map(T::id);
        let previous_position = self.cursor.unwrap_or(0);
        self.listed = Some(listed);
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

    /// Moves the object at `from` in the stored order to `to`, keeping the cursor on the row it
    /// was on. Does nothing unless both are positions in the stored order.
    pub(super) fn reorder(&mut self, from: usize, to: usize) {
        let selected = self.selected().map(T::id);
        let Some(Ok(listed)) = &mut self.listed else {
            return;
        };
        if from >= listed.len() || to >= listed.len() {
            return;
        }
        let row = listed.remove(from);
        listed.insert(to, row);
        self.refilter();
        if let Some(id) = selected {
            self.cursor = self.position_of(id);
        }
    }

    /// Keeps the rows whose name holds `query`, ignoring case, with the cursor on the first.
    pub(super) fn filter(&mut self, query: String) {
        self.query = query;
        self.refilter();
        self.cursor = self.first();
        self.scroll.base_handle().set_offset(Point::default());
    }

    /// Moves the cursor to `position` and scrolls it into view. Returns whether it moved.
    pub(super) fn select(&mut self, position: Option<usize>) -> bool {
        let moved = self.cursor != position;
        self.cursor = position;
        if let Some(position) = position {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
        moved
    }

    /// Puts the cursor on the object, or on the first row when the filter hides it. Returns
    /// whether the cursor moved.
    pub(super) fn select_id(&mut self, id: Uuid) -> bool {
        let position = self.position_of(id).or_else(|| self.first());
        self.select(position)
    }

    /// Moves the cursor one row in `direction`, staying at the ends, and scrolls it into view.
    /// Returns `None` when there is no row to step to, else whether the cursor moved; the scroll
    /// needs a redraw either way.
    pub(super) fn step(&mut self, direction: CursorDirection) -> Option<bool> {
        cursor_index(self.cursor, self.filtered.len(), direction)
            .map(|position| self.select(Some(position)))
    }

    /// The object whose row menu is open.
    pub(super) fn menu_open_for(&self, cx: &App) -> Option<Uuid> {
        self.menu_row.filter(|_| self.row_menu.read(cx).is_open())
    }

    pub(super) fn open_menu(
        &mut self,
        id: Uuid,
        position: Point<Pixels>,
        items: Vec<PopupMenuItem>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.menu_row = Some(id);
        self.row_menu
            .update(cx, |menu, cx| menu.open(position, items, window, cx));
    }

    pub(super) fn close_menu(&self, cx: &mut App) {
        self.row_menu.update(cx, |menu, cx| menu.close(cx));
    }

    /// Closes the row menu of an object that is no longer listed, and gives the list the focus
    /// the menu had.
    pub(super) fn close_orphaned_menu(&self, window: &mut Window, cx: &mut App) {
        let listed = self
            .menu_row
            .is_some_and(|id| self.position_of(id).is_some());
        if !listed && self.row_menu.read(cx).is_open() {
            self.close_menu(cx);
            window.focus(&self.focus, cx);
        }
    }

    /// Where a menu opened by key goes for the row at `position`: see [`menu_origin`].
    pub(super) fn menu_position(
        &self,
        position: usize,
        row_height: impl Fn(usize) -> Pixels,
    ) -> Point<Pixels> {
        menu_origin(&self.scroll, position, row_height)
    }

    /// The line the list shows instead of rows. `kind` names what it lists, in lower case.
    pub(super) fn status(&self, kind: &str) -> Option<SharedString> {
        match &self.listed {
            None => Some("Loading the Library\u{2026}".into()),
            Some(Err(error)) => Some(format!("The {kind} could not be read: {error}").into()),
            Some(Ok(_)) if self.filtered.is_empty() => Some("No matches".into()),
            Some(Ok(_)) => None,
        }
    }
}

/// Where a menu opened by key goes: the top left corner of the row at `position`, or of the part
/// of it that is not scrolled out above the list. `row_height` gives each row's height by
/// position.
fn menu_origin(
    scroll: &VirtualListScrollHandle,
    position: usize,
    row_height: impl Fn(usize) -> Pixels,
) -> Point<Pixels> {
    let scroll = scroll.base_handle();
    let list = scroll.bounds();
    let above = (0..position)
        .map(row_height)
        .fold(px(0.), |total, height| total + height);
    let top = list.top() + scroll.offset().y + above;
    point(list.left(), top.max(list.top()))
}

/// A row list drawn as a virtualized list box, with the Library's row keys: the cursor keys,
/// Enter, F2, Delete and the menu key. `list` is the [`RowList`] state of the kind it draws.
pub(super) struct RowListView<'a, T> {
    pub(super) id: &'static str,
    pub(super) rows_id: &'static str,
    pub(super) list: &'a RowList<T>,
    /// What the list holds, in lower case, for the line shown when it cannot show rows.
    pub(super) kind: &'static str,
    pub(super) row_height: fn(&Library, usize) -> Pixels,
    pub(super) row: RenderRow,
    pub(super) move_cursor: fn(&mut Library, CursorDirection, &mut Context<Library>),
    pub(super) open: fn(&mut Library, Layout, &mut Window, &mut Context<Library>),
    pub(super) rename: RowAction,
    pub(super) delete: RowAction,
    pub(super) show_menu: ShowMenu,
    /// The list's state, found again from the Library when a key acts on it.
    pub(super) state: fn(&Library) -> &RowList<T>,
}

impl<T: Row + 'static> RowListView<'_, T> {
    pub(super) fn render(
        self,
        library: &Library,
        width: Pixels,
        layout: Layout,
        cx: &Context<Library>,
    ) -> Stateful<Div> {
        let count = self.list.shown_count();
        let state = self.state;
        let selection = move |library: &Library| {
            let rows = state(library);
            Some((rows.cursor?, rows.selected()?.id()))
        };
        let list = v_flex()
            .id(self.id)
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.list.focus.clone().tab_stop(count > 0))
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
                if let Some((_, id)) = selection(library) {
                    (self.rename)(library, id, window, cx);
                }
            }))
            .on_action(cx.listener(move |library, _: &DeleteItem, window, cx| {
                if let Some((_, id)) = selection(library) {
                    (self.delete)(library, id, window, cx);
                }
            }))
            .on_action(cx.listener(move |library, _: &ShowItemMenu, window, cx| {
                if let Some((position, id)) = selection(library) {
                    let at = state(library)
                        .menu_position(position, |above| (self.row_height)(library, above));
                    (self.show_menu)(library, id, at, window, cx);
                }
            }));

        if let Some(status) = self.list.status(self.kind) {
            return list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        }
        let sizes = (0..count)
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
            .track_scroll(&self.list.scroll),
        )
    }
}

/// A list box option named `name`, `height` tall, that opens the row menu of `id` on a right
/// press.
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

/// Builds the row menu entries for the row `id`, each running its action on the Library without
/// keeping the Library alive.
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
