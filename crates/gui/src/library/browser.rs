//! The Library's row browser: the stored objects of every kind shown as rows, and, for the kind
//! on show, the rows the name filter keeps, the keyboard cursor among them, the row being renamed
//! and the row whose menu is open.

use std::collections::HashMap;

use adamantine_core::preset::{NamedPreset, PresetKind};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Pixels, Point, ScrollStrategy,
    SharedString, Subscription, Window, point, px,
};
use gpui_component::VirtualListScrollHandle;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::text::TextViewState;
use uuid::Uuid;

use super::grid::{Layout, name_matches};
use super::items::{Item, RowId};
use super::request::{LibraryRequest, RowItem, with_preset_kind};
use super::{Kind, Library};
use crate::keyboard::{CursorDirection, cursor_index};
use crate::markdown::{markdown_state, prepare};
use crate::row_menu::RowMenu;

/// A row whose name is replaced by an input while it is renamed.
pub(super) struct Renaming {
    item: RowItem,
    pub(super) input: Entity<InputState>,
    pub(super) error: Option<SharedString>,
    _enter_subscription: Subscription,
}

pub(super) struct Browser {
    /// The objects of each kind shown as rows in their stored order, or why they could not be read.
    lists: HashMap<Kind, Result<Vec<Item>, String>>,
    /// The kind on show, which is the only one with a cursor, a filter or a row in use.
    pub(super) kind: Kind,
    query: String,
    /// Positions in the stored order of the rows the filter keeps.
    shown: Vec<usize>,
    /// The selected row's position in `shown`.
    cursor: Option<usize>,
    pub(super) focus: FocusHandle,
    pub(super) scroll: VirtualListScrollHandle,
    /// The menu of a row, or of a card.
    pub(super) menu: Entity<RowMenu>,
    /// The row the menu was last opened for, or `None` for a card.
    menu_row: Option<RowId>,
    renaming: Option<Renaming>,
    /// Why the last action on the selected row did nothing.
    pub(super) note: Option<SharedString>,
    /// The selected row's [`Item::markdown`], rendered as the cursor moves to it.
    pub(super) text: Option<Entity<TextViewState>>,
}

impl Browser {
    pub(super) fn new(kind: Kind, cx: &mut App) -> Self {
        Self {
            lists: HashMap::new(),
            kind,
            query: String::new(),
            shown: Vec::new(),
            cursor: None,
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            menu: cx.new(|_| RowMenu::default()),
            menu_row: None,
            renaming: None,
            note: None,
            text: None,
        }
    }

    /// Every stored object of `kind` in its stored order, or why they could not be read. Empty for
    /// a kind shown as cards.
    pub(super) fn stored(&self, kind: Kind) -> Result<&[Item], &str> {
        match self.lists.get(&kind) {
            Some(Ok(items)) => Ok(items),
            Some(Err(error)) => Err(error),
            None => Ok(&[]),
        }
    }

    /// Every stored object of the kind on show, whatever the filter hides.
    pub(super) fn all(&self) -> &[Item] {
        self.stored(self.kind).unwrap_or_default()
    }

    /// The rows the filter keeps, in order.
    pub(super) fn shown(&self) -> impl ExactSizeIterator<Item = &Item> {
        let items = self.all();
        self.shown.iter().map(|index| &items[*index])
    }

    pub(super) fn get(&self, id: &RowId) -> Option<&Item> {
        self.all().iter().find(|item| item.id() == *id)
    }

    pub(super) fn get_mut(&mut self, id: &RowId) -> Option<&mut Item> {
        let items = self.lists.get_mut(&self.kind)?.as_mut().ok()?;
        items.iter_mut().find(|item| item.id() == *id)
    }

    /// The object of the row at `position` among those the filter keeps.
    pub(super) fn at(&self, position: usize) -> Option<&Item> {
        Some(&self.all()[*self.shown.get(position)?])
    }

    pub(super) fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub(super) fn selected(&self) -> Option<&Item> {
        self.at(self.cursor?)
    }

    fn position_of(&self, id: &RowId) -> Option<usize> {
        self.shown().position(|item| item.id() == *id)
    }

    /// What holds the focus while it is in the list: the cursor's row in a list whose rows hold
    /// controls of their own, or the list itself.
    pub(super) fn row_focus(&self) -> &FocusHandle {
        match self.selected() {
            Some(Item::RegexRule(listed)) => &listed.focus,
            _ => &self.focus,
        }
    }

    fn refilter(&mut self) {
        self.shown = self
            .all()
            .iter()
            .enumerate()
            .filter(|(_, item)| name_matches(item.name(), &self.query))
            .map(|(index, _)| index)
            .collect();
    }

    /// Scrolls the row at `position` into view on the next frame.
    fn reveal(&self, position: usize) {
        match self.kind {
            // Its rows are the children of a plain scrolling element.
            Kind::RegexRule => self.scroll.base_handle().scroll_to_item(position),
            _ => self
                .scroll
                .scroll_to_item(position, ScrollStrategy::Nearest),
        }
    }

    fn render_text(&mut self, cx: &mut App) {
        let text = self.selected().and_then(Item::markdown);
        let markdown = text.map(|text| prepare(text).markdown);
        self.text = markdown.map(|text| cx.new(|cx| markdown_state(&text, cx)));
    }

    /// Lists `items` as the objects of `kind`, or why they could not be read. The kind on show
    /// keeps its selection: if the selected object was removed, the cursor stays at its former
    /// position, clamped to the list and scrolled into view.
    pub(super) fn relist(&mut self, kind: Kind, items: Result<Vec<Item>, String>, cx: &mut App) {
        if kind != self.kind {
            self.lists.insert(kind, items);
            return;
        }
        let selected = self.selected().map(Item::id);
        let former = self.cursor.unwrap_or(0);
        self.lists.insert(kind, items);
        self.refilter();
        let position = selected.as_ref().and_then(|id| self.position_of(id));
        self.cursor = position.or_else(|| {
            let last = self.shown.len().checked_sub(1)?;
            let removed = selected.is_some_and(|id| self.get(&id).is_none());
            Some(if removed { former.min(last) } else { 0 })
        });
        if position.is_none()
            && let Some(cursor) = self.cursor
        {
            self.reveal(cursor);
        }
        self.render_text(cx);
    }

    /// Moves the object at `from` in the stored order to `to`, with the cursor on it. Returns
    /// `false`, and does nothing, unless both are positions in that order.
    pub(super) fn reorder(&mut self, from: usize, to: usize, cx: &mut App) -> bool {
        let Some(Ok(items)) = self.lists.get_mut(&self.kind) else {
            return false;
        };
        if from >= items.len() || to >= items.len() {
            return false;
        }
        let item = items.remove(from);
        let id = item.id();
        items.insert(to, item);
        self.refilter();
        self.select_id(&id, cx);
        true
    }

    /// Shows the objects of `kind`, which [`Self::filter`] then lists.
    pub(super) fn show_kind(&mut self, kind: Kind) {
        self.kind = kind;
        self.scroll = VirtualListScrollHandle::new();
    }

    /// Keeps the rows whose name holds `query`, ignoring case, with the cursor on the first. Ends
    /// whatever was in progress on a row.
    pub(super) fn filter(&mut self, query: String, cx: &mut App) {
        self.settle(cx);
        self.query = query;
        self.refilter();
        self.cursor = (!self.shown.is_empty()).then_some(0);
        self.scroll.base_handle().set_offset(Point::default());
        self.render_text(cx);
    }

    /// Ends whatever was in progress on a row.
    pub(super) fn settle(&mut self, cx: &mut App) {
        self.renaming = None;
        self.note = None;
        self.close_menu(cx);
    }

    /// Moves the cursor to `position` and scrolls it into view. Leaving a row dismisses its note.
    fn select(&mut self, position: Option<usize>, cx: &mut App) {
        let moved = self.cursor != position;
        self.cursor = position;
        if let Some(position) = position {
            self.reveal(position);
        }
        if moved {
            self.note = None;
            self.render_text(cx);
        }
    }

    /// Puts the cursor on the object, or on the first row when the filter hides it.
    pub(super) fn select_id(&mut self, id: &RowId, cx: &mut App) {
        let first = (!self.shown.is_empty()).then_some(0);
        self.select(self.position_of(id).or(first), cx);
    }

    /// Puts the cursor on the clicked row. Returns `false`, and leaves the cursor where it is, when
    /// the row was no longer listed by the time the click on it arrived.
    pub(super) fn select_clicked(&mut self, id: &RowId, cx: &mut App) -> bool {
        let position = self.position_of(id);
        if position.is_some() {
            self.select(position, cx);
        }
        position.is_some()
    }

    /// Moves the cursor one row in `direction`, staying at the ends, and scrolls it into view.
    /// Returns whether there was a row to step to.
    pub(super) fn step(&mut self, direction: CursorDirection, cx: &mut App) -> bool {
        let position = cursor_index(self.cursor, self.shown.len(), direction);
        if position.is_some() {
            self.select(position, cx);
        }
        position.is_some()
    }

    /// Opens the menu of `row`, or of a card without one.
    pub(super) fn open_menu(
        &mut self,
        row: Option<RowId>,
        at: Point<Pixels>,
        items: Vec<PopupMenuItem>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.menu_row = row;
        self.menu
            .update(cx, |menu, cx| menu.open(at, items, window, cx));
    }

    fn close_menu(&self, cx: &mut App) {
        self.menu.update(cx, |menu, cx| menu.close(cx));
    }

    /// Closes the menu of a row that is no longer listed, and gives the list the focus the menu
    /// had.
    pub(super) fn close_orphaned_menu(&self, window: &mut Window, cx: &mut App) {
        let orphaned = self
            .menu_row
            .as_ref()
            .is_some_and(|id| self.position_of(id).is_none());
        if orphaned && self.menu.read(cx).is_open() {
            self.close_menu(cx);
            window.focus(&self.focus, cx);
        }
    }

    /// Where a menu opened by key goes: the top left corner of the row at the cursor, or of the
    /// part of it that is not scrolled out above the list.
    pub(super) fn menu_origin(&self) -> Option<Point<Pixels>> {
        let scroll = self.scroll.base_handle();
        let list = scroll.bounds();
        let above = self
            .shown()
            .enumerate()
            .take(self.cursor?)
            .map(|(position, item)| match item {
                Item::RegexRule(_) => scroll
                    .bounds_for_item(position)
                    .map_or(item.height(), |bounds| bounds.size.height),
                _ => item.height(),
            })
            .fold(px(0.), |total, height| total + height);
        let top = list.top() + scroll.offset().y + above;
        Some(point(list.left(), top.max(list.top())))
    }

    pub(super) fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    pub(super) fn renaming(&self, id: &RowId) -> Option<&Renaming> {
        self.renaming
            .as_ref()
            .filter(|renaming| RowId::Object(renaming.item.uuid()) == *id)
    }

    /// Stops a rename without moving the focus, as a click on another row does.
    pub(super) fn drop_rename(&mut self) {
        self.renaming = None;
    }

    /// The line the list shows instead of rows.
    pub(super) fn status(&self) -> Option<SharedString> {
        match self.stored(self.kind) {
            Err(error) => {
                let plural = self.kind.plural();
                Some(format!("The {plural} could not be read: {error}").into())
            }
            Ok(_) if self.shown.is_empty() => Some("No matches".into()),
            Ok(_) => None,
        }
    }
}

impl Library {
    /// The accessible labels of the rows the list shows, in order.
    pub fn row_labels(&self, cx: &App) -> Vec<String> {
        self.browser
            .shown()
            .map(|item| self.row_label(item, cx))
            .collect()
    }

    /// The UUID of the object at the cursor of the list, for a kind that has them.
    pub fn selected_row(&self) -> Option<Uuid> {
        self.browser.selected()?.id().uuid()
    }

    /// Whether what draws [`Self::note`] is on screen: the details for a World book, else the list,
    /// which has no room for it in place of rows, except below the regex rules.
    pub(super) fn draws_note(&self) -> bool {
        let wide = self.layout == Layout::Wide;
        let (list, details) = (wide || !self.detail_view, wide || self.detail_view);
        let drawn = match self.browser.kind {
            Kind::WorldBook => details && self.browser.selected().is_some(),
            Kind::RegexRule => list && self.stored_count(Kind::RegexRule) != Some(0),
            _ => list && self.browser.status().is_none(),
        };
        drawn && !self.holds_editor_or_import()
    }

    /// Why the last change asked of the list, or of its selected row, did nothing, while that is
    /// drawn.
    pub fn note(&self) -> Option<&SharedString> {
        let note = match self.browser.kind {
            Kind::RegexRule => &self.regex.error,
            _ => &self.browser.note,
        };
        note.as_ref().filter(|_| self.draws_note())
    }

    /// Why the name typed into the row being renamed was refused.
    pub fn rename_error(&self) -> Option<&str> {
        self.browser.renaming.as_ref()?.error.as_deref()
    }

    /// The UUID of the object whose row menu is open.
    pub fn menu_row(&self, cx: &App) -> Option<Uuid> {
        self.browser
            .menu_row
            .as_ref()
            .filter(|_| self.browser.menu.read(cx).is_open())?
            .uuid()
    }

    /// The kind of presets on show, when one of its built-ins is not stored, which is when Restore
    /// deleted built-ins is offered.
    pub(super) fn restorable_kind(&self) -> Option<PresetKind> {
        let kind = self.browser.kind.preset_kind()?;
        let missing = with_preset_kind!(kind, T => {
            <T as NamedPreset>::built_ins()
                .iter()
                .any(|built_in| self.browser.get(&RowId::Object(built_in.id)).is_none())
        });
        (missing && !self.browser.all().is_empty()).then_some(kind)
    }

    /// Replaces the name in the row of `item` with an input holding it. Enter asks for the name
    /// typed to be stored, and Escape cancels.
    pub(super) fn begin_rename(
        &mut self,
        item: RowItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = RowId::Object(item.uuid());
        if self.browser.renaming(&id).is_some() {
            return;
        }
        let Some(name) = self.browser.get(&id).map(|row| row.name().to_owned()) else {
            return;
        };
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(name, window, cx);
            input.focus(window, cx);
            input
        });
        let enter_subscription = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let name = input.read(cx).value().to_string();
                cx.emit(LibraryRequest::Rename(item, name).into());
            }
        });
        self.browser.settle(cx);
        self.browser.select_id(&id, cx);
        self.browser.renaming = Some(Renaming {
            item,
            input,
            error: None,
            _enter_subscription: enter_subscription,
        });
        self.detail_view = false;
        cx.notify();
    }

    /// Ends the rename under way, giving the list the focus back.
    pub(super) fn end_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser.renaming.take().is_some() {
            window.focus(&self.browser.focus, cx);
            cx.notify();
        }
    }

    /// Ends the rename of `item` to `name`, with the cursor on it, or says at the row why `name`
    /// was refused. Returns `false`, and leaves the row as it is, when its input no longer holds
    /// that name: the answer is then not about what is being typed.
    pub(crate) fn rename_answered(
        &mut self,
        item: RowItem,
        name: &str,
        answer: Result<(), &str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(renaming) =
            self.browser.renaming.as_mut().filter(|renaming| {
                renaming.item == item && renaming.input.read(cx).value() == name
            })
        else {
            return false;
        };
        match answer {
            Ok(()) => {
                self.end_rename(window, cx);
                self.browser.select_id(&RowId::Object(item.uuid()), cx);
            }
            Err(reason) => renaming.error = Some(reason.to_owned().into()),
        }
        cx.notify();
        true
    }
}
