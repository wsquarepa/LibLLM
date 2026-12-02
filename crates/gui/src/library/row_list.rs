//! What a Library kind shown as a row list holds: the stored objects in name order, the rows the
//! filter keeps, the keyboard cursor, the row being renamed and the row menu.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Pixels, Point, ScrollStrategy,
    SharedString, Subscription, Window, point, px,
};
use gpui_component::VirtualListScrollHandle;
use gpui_component::input::{InputEvent, InputState};
use uuid::Uuid;

use super::Library;
use crate::row_menu::RowMenu;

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
    pub(super) fn first(&self) -> Option<usize> {
        (!self.filtered.is_empty()).then_some(0)
    }

    pub(super) fn get(&self, id: Uuid) -> Option<&T> {
        self.all().iter().find(|row| row.id() == id)
    }

    pub(super) fn at(&self, position: usize) -> Option<&T> {
        self.all().get(*self.filtered.get(position)?)
    }

    pub(super) fn selected(&self) -> Option<&T> {
        self.at(self.cursor?)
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

    pub(super) fn position_of(&self, id: Uuid) -> Option<usize> {
        (0..self.filtered.len())
            .find(|position| self.at(*position).is_some_and(|row| row.id() == id))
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

    pub(super) fn row_height(&self, position: usize) -> Pixels {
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
        self.select(self.position_of(id).or_else(|| self.first()));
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
    pub(super) fn end_rename(&mut self, window: &mut Window, cx: &mut App) -> bool {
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
    pub(super) fn menu_position(&self, position: usize) -> Point<Pixels> {
        let scroll = self.scroll.base_handle();
        let list = scroll.bounds();
        let above = (0..position)
            .map(|above| self.row_height(above))
            .fold(px(0.), |total, height| total + height);
        let top = list.top() + scroll.offset().y + above;
        point(list.left(), top.max(list.top()))
    }
}
