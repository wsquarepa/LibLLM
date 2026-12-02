//! The state every Library row list keeps, whatever kind it lists: the stored objects, the ones
//! the name filter keeps, the keyboard cursor among them, and the row whose context menu is
//! open.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Pixels, Point, ScrollStrategy,
    SharedString, WeakEntity, Window, point, px,
};
use gpui_component::VirtualListScrollHandle;
use gpui_component::menu::PopupMenuItem;
use uuid::Uuid;

use super::Library;
use crate::keyboard::{CursorDirection, cursor_index};
use crate::row_menu::RowMenu;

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

    fn position_of(&self, id: Uuid) -> Option<usize> {
        (0..self.filtered.len())
            .find(|position| self.at(*position).is_some_and(|row| row.id() == id))
    }

    fn refilter(&mut self) {
        let query = self.query.to_lowercase();
        self.filtered = self
            .all()
            .iter()
            .enumerate()
            .filter(|(_, row)| row.name().to_lowercase().contains(&query))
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
    fn select(&mut self, position: Option<usize>) -> bool {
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

    /// Where a menu opened by key goes: the top left corner of the row at `position`, or of the
    /// part of it that is not scrolled out above the list. `row_height` gives each row's height
    /// by position.
    pub(super) fn menu_position(
        &self,
        position: usize,
        row_height: impl Fn(usize) -> Pixels,
    ) -> Point<Pixels> {
        let scroll = self.scroll.base_handle();
        let list = scroll.bounds();
        let above = (0..position)
            .map(row_height)
            .fold(px(0.), |total, height| total + height);
        let top = list.top() + scroll.offset().y + above;
        point(list.left(), top.max(list.top()))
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

/// What a row menu entry runs on the Library for the row it was opened on.
pub(super) type RowAction = fn(&mut Library, Uuid, &mut Window, &mut Context<Library>);

/// A row menu entry labelled `label` that runs `run` for the row `id`.
pub(super) fn menu_item(
    library: &WeakEntity<Library>,
    id: Uuid,
    label: &'static str,
    run: RowAction,
) -> PopupMenuItem {
    let library = library.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        library
            .update(cx, |library, cx| run(library, id, window, cx))
            .ok();
    })
}
