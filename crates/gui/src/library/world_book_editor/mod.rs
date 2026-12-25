//! The World book editor: the whole book as one draft, with a Name field, the filterable ordered
//! list of its entries, and the form of the selected entry.
//!
//! The draft's entries live here as plain data. The form's inputs show the selected entry and
//! write each change back into it, so selecting another entry shows that entry's values and a
//! save reads the data, not the inputs.

mod entry_form;
mod entry_list;

use std::str::FromStr;

use adamantine_core::worldinfo::Entry;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Pixels,
    ScrollHandle, Subscription, Window, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use thiserror::Error;

use super::editor::{DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_page};
use super::grid::Layout;
use super::request::{Draft, LibraryRequest};
use super::world_book_draft::{
    NEW_BOOK_NAME, WorldBookDraft, entry_label, entry_matches, entry_name, never_activates_hint,
};
use super::{CloseDetail, Kind, LibraryEvent, NewItem, PADDING};
use crate::chip_field::{ChipField, ChipSelectors, ChipsChanged};
use crate::dialog_controls::{page, room};
use crate::keyboard::LIBRARY_DETAIL_VIEW_CONTEXT;
use crate::long_text::{LongTextEvent, LongTextField};
use crate::ordered_list::{OrderedList, RowMoved};

const WORLD_BOOK_EDITOR_SELECTOR: &str = "world-book-editor";
/// The way back from the form to the list where only one of them is on show.
pub const ENTRY_BACK_SELECTOR: &str = "world-book-entry-back";
pub const ENTRY_FILTER_SELECTOR: &str = "world-book-entry-filter";
pub const NEW_ENTRY_SELECTOR: &str = "world-book-new-entry";
pub const ENTRY_TITLE_SELECTOR: &str = "world-book-entry-title";
pub const ENTRY_KEYS_SELECTOR: &str = "world-book-entry-keys";
pub const ENTRY_SECONDARY_KEYS_SELECTOR: &str = "world-book-entry-secondary-keys";
pub const ENTRY_CONTENT_SELECTOR: &str = "world-book-entry-content";
pub const ENTRY_ENABLED_SELECTOR: &str = "world-book-entry-enabled";
pub const ENTRY_CONSTANT_SELECTOR: &str = "world-book-entry-constant";
pub const ENTRY_SELECTIVE_SELECTOR: &str = "world-book-entry-selective";
pub const ENTRY_CASE_SELECTOR: &str = "world-book-entry-case";
pub const ENTRY_DEPTH_SELECTOR: &str = "world-book-entry-depth";
pub const ENTRY_ORDER_SELECTOR: &str = "world-book-entry-order";
pub const ENTRY_DEPTH_ERROR_SELECTOR: &str = "world-book-entry-depth-error";
pub const ENTRY_ORDER_ERROR_SELECTOR: &str = "world-book-entry-order-error";
pub const ENTRY_EXPAND_SELECTOR: &str = "world-book-entry-expand";
pub const ENTRY_HINT_SELECTOR: &str = "world-book-entry-hint";

/// Names an entry's row so headless tests can find it. `index` counts from 0 in the full list.
pub fn entry_row_selector(index: usize) -> String {
    format!("world-book-entry-{index}")
}

/// What the list says when the filter keeps none of the entries.
pub const ENTRY_NO_MATCHES_SELECTOR: &str = "world-book-entry-no-matches";

/// Names the button that removes an entry. `index` counts from 0 in the full list.
pub fn entry_remove_selector(index: usize) -> String {
    format!("world-book-entry-remove-{index}")
}

/// Names one of the selected entry's key chips so headless tests can find it.
pub fn key_chip_selector(index: usize) -> String {
    format!("world-book-entry-key-{index}")
}

fn secondary_chip_selector(index: usize) -> String {
    format!("world-book-entry-secondary-key-{index}")
}

/// The width of the list beside the form.
const LIST_WIDTH: Pixels = px(336.);

/// Where the keyboard focus is in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorPart {
    Name,
    Filter,
    EntryList,
    Form,
}

/// Which half of the editor is on show where the Library is too narrow for both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Half {
    List,
    Form,
}

/// Why a draft cannot be saved: a number the form holds is not one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub(super) enum DraftError {
    #[error("Depth must be a whole number, 0 or more")]
    Depth,
    #[error("Order must be a whole number")]
    Order,
}

struct EditorEntry {
    data: Entry,
    /// Follows the entry through moves, and is the list row's focus.
    focus: FocusHandle,
    /// What was typed into Depth or Order and is not a number. The entry keeps its last number,
    /// and the text and its error stay with the entry while another one is selected.
    unparsed: Unparsed,
}

#[derive(Default)]
struct Unparsed {
    depth: Option<String>,
    order: Option<String>,
}

impl Unparsed {
    fn slot(&mut self, field: DraftError) -> &mut Option<String> {
        match field {
            DraftError::Depth => &mut self.depth,
            DraftError::Order => &mut self.order,
        }
    }

    fn error(&self) -> Option<DraftError> {
        self.depth
            .as_ref()
            .map(|_| DraftError::Depth)
            .or(self.order.as_ref().map(|_| DraftError::Order))
    }
}

struct EntryForm {
    title: Entity<InputState>,
    keys: Entity<ChipField>,
    secondary: Entity<ChipField>,
    content: Entity<LongTextField>,
    depth: Entity<InputState>,
    order: Entity<InputState>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The number whose error is to be scrolled into view as it is drawn, and with it its field,
    /// which is just above.
    reveal: Option<DraftError>,
}

pub struct WorldBookEditor {
    /// The draft as it started or was last stored, which the form is compared with to tell whether
    /// it changed.
    original: WorldBookDraft,
    head: DraftHead,
    filter: Entity<InputState>,
    list: Entity<OrderedList>,
    list_focus: FocusHandle,
    /// Scrolls the entry rows, which the ordered list draws.
    list_scroll: ScrollHandle,
    entries: Vec<EditorEntry>,
    selected: Option<usize>,
    form: EntryForm,
    half: Half,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for WorldBookEditor {}

impl WorldBookEditor {
    /// A form that starts as `original`, with the entry at `selected` (or the first) selected,
    /// and is unchanged until the user changes it.
    pub(super) fn new(
        original: WorldBookDraft,
        selected: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let head = DraftHead::new(&original.name, NEW_BOOK_NAME, window, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter entries"));
        let list = cx.new(|_| OrderedList::default());
        let form = EntryForm::new(window, cx);
        let list_focus = cx.focus_handle();
        let entries: Vec<EditorEntry> = original
            .entries
            .iter()
            .map(|data| EditorEntry {
                data: data.clone(),
                focus: cx.focus_handle(),
                unparsed: Unparsed::default(),
            })
            .collect();
        let selected = selected
            .filter(|index| *index < entries.len())
            .or_else(|| (!entries.is_empty()).then_some(0));
        let subscriptions = vec![
            // Tab, Shift+Tab or a click into the list lands on a row; moves between rows are the
            // editor's own and select as they go.
            cx.on_focus_in(&list_focus, window, Self::select_focused_row),
            cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&list, |editor, _, &RowMoved(from, to), cx| {
                editor.move_entry(from, to, cx);
            }),
            cx.subscribe(&form.title, |editor, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.title_changed(cx);
                }
            }),
            cx.subscribe(
                &form.content,
                |editor, _, event: &LongTextEvent, cx| match event {
                    LongTextEvent::Changed => editor.content_changed(cx),
                    LongTextEvent::Resized => cx.notify(),
                    LongTextEvent::Blurred => {}
                },
            ),
            cx.subscribe(&form.depth, |editor, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.number_changed(
                        DraftError::Depth,
                        |entry, depth| entry.depth = depth,
                        cx,
                    );
                }
            }),
            cx.subscribe(&form.order, |editor, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.number_changed(
                        DraftError::Order,
                        |entry, order| entry.order = order,
                        cx,
                    );
                }
            }),
            cx.subscribe(&form.keys, |editor, _, _: &ChipsChanged, cx| {
                editor.sync_keys(cx);
            }),
            cx.subscribe(&form.secondary, |editor, _, _: &ChipsChanged, cx| {
                editor.sync_keys(cx);
            }),
        ];
        let mut editor = Self {
            original,
            head,
            filter,
            list,
            list_focus,
            list_scroll: ScrollHandle::new(),
            entries,
            selected,
            form,
            half: Half::List,
            _subscriptions: subscriptions,
        };
        editor.load_form(window, cx);
        editor
    }

    /// The entries as the form holds them, in list order.
    pub fn entries(&self) -> Vec<Entry> {
        self.entries
            .iter()
            .map(|entry| entry.data.clone())
            .collect()
    }

    /// The position in the list of the selected entry.
    pub fn selected_entry(&self) -> Option<usize> {
        self.selected
    }

    /// What the rows the filter keeps announce, in order.
    pub fn entry_labels(&self, cx: &App) -> Vec<String> {
        let total = self.entries.len();
        self.shown(cx)
            .into_iter()
            .map(|index| entry_label(&self.entries[index].data, index, total))
            .collect()
    }

    /// What the selected entry's key chips announce.
    pub fn key_labels(&self, cx: &App) -> Vec<String> {
        self.form.keys.read(cx).labels()
    }

    /// The non-blocking hint that the selected entry never activates.
    pub fn hint(&self) -> Option<String> {
        never_activates_hint(self.selected_data()?)
    }

    /// What stands in place of the form while no entry is selected. A book with entries can have
    /// none selected once a delete under the filter leaves no shown entry to move to.
    pub fn form_placeholder(&self) -> Option<&'static str> {
        match (self.selected, self.entries.is_empty()) {
            (Some(_), _) => None,
            (None, true) => Some("No entries."),
            (None, false) => Some("No entry selected."),
        }
    }

    /// Whether the content field fills the editor.
    pub fn expanded(&self, cx: &App) -> bool {
        self.form.content.read(cx).is_expanded()
    }

    /// The live token count under the content field.
    pub fn token_line(&self, cx: &App) -> Option<String> {
        self.form.content.read(cx).token_line(cx)
    }

    /// Which part of the editor holds the keyboard focus.
    pub fn focused_part(&self, window: &Window, cx: &App) -> Option<EditorPart> {
        if self.head.focus_handle(cx).is_focused(window) {
            Some(EditorPart::Name)
        } else if self.filter.read(cx).focus_handle(cx).is_focused(window) {
            Some(EditorPart::Filter)
        } else if self.list_focus.contains_focused(window, cx) {
            Some(EditorPart::EntryList)
        } else if self.form.focus.contains_focused(window, cx) {
            Some(EditorPart::Form)
        } else {
            None
        }
    }

    /// Puts the focus in the filter of the entries.
    pub(super) fn focus_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.focus(window, cx));
    }

    fn selected_data(&self) -> Option<&Entry> {
        self.entries.get(self.selected?).map(|entry| &entry.data)
    }

    fn selected_data_mut(&mut self) -> Option<&mut Entry> {
        let index = self.selected?;
        self.entries.get_mut(index).map(|entry| &mut entry.data)
    }

    /// The positions in the list of the entries the filter keeps.
    fn shown(&self, cx: &App) -> Vec<usize> {
        let query = self.filter.read(cx).value();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry_matches(&entry.data, &query))
            .map(|(index, _)| index)
            .collect()
    }

    /// The first entry holding a number that is not one, and which number that is.
    fn unparsed(&self) -> Option<(usize, DraftError)> {
        self.entries
            .iter()
            .enumerate()
            .find_map(|(index, entry)| Some((index, entry.unparsed.error()?)))
    }

    /// Selects the entry at `index` with the focus in the field of the number `error` is about.
    fn show_unparsed(
        &mut self,
        index: usize,
        error: DraftError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(Some(index), window, cx);
        self.collapse(window, cx);
        self.half = Half::Form;
        let field = match error {
            DraftError::Depth => &self.form.depth,
            DraftError::Order => &self.form.order,
        };
        field.update(cx, |field, cx| field.focus(window, cx));
        self.form.reveal = Some(error);
    }

    /// What the form spells, with the typed keys that are not chips yet, or why its numbers cannot
    /// be saved, naming the entry of [`Self::unparsed`].
    fn draft(&self, cx: &App) -> Result<WorldBookDraft, String> {
        let mut entries = self.entries();
        if let Some(entry) = self.selected.and_then(|index| entries.get_mut(index)) {
            for (field, keys) in [
                (&self.form.keys, &mut entry.keys),
                (&self.form.secondary, &mut entry.secondary_keys),
            ] {
                let pending = field.read(cx).pending(cx);
                keys.extend((!pending.is_empty()).then_some(pending));
            }
        }
        if let Some((index, error)) = self.unparsed() {
            let entry = &entries[index];
            let name = entry_name(&entry.title, &entry.keys);
            return Err(format!("{name}: {error}"));
        }
        Ok(WorldBookDraft {
            id: self.original.id,
            name: self.head.name(cx),
            entries,
        })
    }

    /// Selects the entry at `index`, keeping what was typed into the key fields for the entry it
    /// leaves.
    fn select(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == index {
            return;
        }
        self.commit_pending(window, cx);
        self.selected = index;
        self.load_form(window, cx);
        cx.notify();
    }

    fn move_entry(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from >= self.entries.len() || to >= self.entries.len() {
            return;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.selected = self.selected.map(|selected| match selected {
            selected if selected == from => to,
            selected if from < selected && selected <= to => selected - 1,
            selected if to <= selected && selected < from => selected + 1,
            selected => selected,
        });
        cx.notify();
    }

    /// Appends an entry with the defaults and selects it, with the Title field ready.
    fn new_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_pending(window, cx);
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
        self.entries.push(EditorEntry {
            data: Entry::blank(),
            focus: cx.focus_handle(),
            unparsed: Unparsed::default(),
        });
        self.selected = Some(self.entries.len() - 1);
        self.load_form(window, cx);
        self.focus_title(window, cx);
    }

    /// Removes the entry at `index`, without asking. Another entry that is selected stays
    /// selected, with its form as typed. In place of the selected one its nearest shown neighbour
    /// is selected and takes the focus, and when the filter leaves nothing shown, nothing is
    /// selected and the filter takes it. The focus also goes there from the row of another entry
    /// that is removed.
    fn delete_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.entries.len() {
            return;
        }
        let was_selected = self.selected == Some(index);
        let had_focus = self.entries.remove(index).focus.is_focused(window);
        let shown = self.shown(cx);
        let neighbour = shown
            .iter()
            .copied()
            .find(|&shown| shown >= index)
            .or_else(|| shown.last().copied());
        if was_selected {
            self.selected = neighbour;
            self.load_form(window, cx);
        } else {
            self.selected = self
                .selected
                .map(|selected| selected - usize::from(selected > index));
        }
        if was_selected || had_focus {
            self.focus_entry(neighbour, window, cx);
        }
        self.changed(cx);
    }

    /// Gives the focus to the row of the entry at `index`, or without one to the filter, which then
    /// hides every entry, or to the Name field where the book has none.
    fn focus_entry(&self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        match index.and_then(|index| self.entries.get(index)) {
            Some(entry) => window.focus(&entry.focus, cx),
            None if self.entries.is_empty() => window.focus(&self.head.focus_handle(cx), cx),
            None => self
                .filter
                .update(cx, |filter, cx| filter.focus(window, cx)),
        }
    }

    fn title_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.form.title.read(cx).value().to_string();
        if let Some(entry) = self.selected_data_mut()
            && entry.title != text
        {
            entry.title = text;
            // A refusal names the entry it is about.
            self.changed(cx);
        }
    }

    fn content_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.form.content.read(cx).value(cx);
        if let Some(entry) = self.selected_data_mut()
            && entry.content != text
        {
            entry.content = text;
        }
        cx.notify();
    }

    /// Writes the number typed into the field whose error is `field` into the selected entry
    /// with `set`, or keeps the entry's last number and holds the text, whose error shows under
    /// the form.
    fn number_changed<T: FromStr>(
        &mut self,
        field: DraftError,
        set: impl FnOnce(&mut Entry, T),
        cx: &mut Context<Self>,
    ) {
        let input = match field {
            DraftError::Depth => &self.form.depth,
            DraftError::Order => &self.form.order,
        };
        let text = input.read(cx).value().to_string();
        let Some(entry) = self.selected.and_then(|index| self.entries.get_mut(index)) else {
            return;
        };
        match text.trim().parse::<T>() {
            Ok(number) => {
                set(&mut entry.data, number);
                *entry.unparsed.slot(field) = None;
            }
            Err(_) => *entry.unparsed.slot(field) = Some(text),
        }
        self.changed(cx);
    }

    /// Copies the key chips into the selected entry.
    fn sync_keys(&mut self, cx: &mut Context<Self>) {
        let keys = self.form.keys.read(cx).texts();
        let secondary = self.form.secondary.read(cx).texts();
        if let Some(entry) = self.selected_data_mut()
            && (&entry.keys, &entry.secondary_keys) != (&keys, &secondary)
        {
            entry.keys = keys;
            entry.secondary_keys = secondary;
            // A refusal names an entry without a title by its keys.
            self.head.clear_error();
        }
        cx.notify();
    }

    /// Makes the text typed into the key fields chips of the selected entry.
    fn commit_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.form.keys, &self.form.secondary] {
            field.update(cx, |field, cx| field.commit_pending(window, cx));
        }
        self.sync_keys(cx);
    }

    fn set_flag(&mut self, flag: entry_form::Flag, on: bool, cx: &mut Context<Self>) {
        if let Some(entry) = self.selected_data_mut() {
            flag.set(entry, on);
            let selective = entry.selective;
            self.form
                .secondary
                .update(cx, |secondary, cx| secondary.set_disabled(!selective, cx));
        }
        cx.notify();
    }
}

impl LibraryEditor for WorldBookEditor {
    const KIND: Kind = Kind::WorldBook;

    type Stored = WorldBookDraft;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.head.name(cx) != self.original.name
            || self.entries.len() != self.original.entries.len()
            || self
                .entries
                .iter()
                .zip(&self.original.entries)
                .any(|(entry, original)| entry.data != *original)
            || !self.form.keys.read(cx).pending(cx).is_empty()
            || !self.form.secondary.read(cx).pending(cx).is_empty()
            || self
                .entries
                .iter()
                .any(|entry| entry.unparsed.error().is_some())
    }

    fn save(
        &mut self,
        editor: EditorId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        self.commit_pending(window, cx);
        if let Some((index, error)) = self.unparsed() {
            self.show_unparsed(index, error, window, cx);
        }
        self.request(editor, cx)
    }

    fn request(&self, editor: EditorId, cx: &App) -> Result<LibraryEvent, Refusal> {
        self.draft(cx)
            .map(|draft| LibraryRequest::save(editor, Draft::WorldBook(draft)).into())
            .map_err(Refusal::Form)
    }

    fn continue_on(&mut self, stored: WorldBookDraft) {
        self.head.stored_as(&stored.name);
        self.original = stored;
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.form
            .content
            .update(cx, |content, cx| content.collapse(window, cx))
    }
}

impl WorldBookEditor {
    /// The half a narrow Library shows: the one the focus is in, and while it is in neither, as on
    /// a button of the footer or just put where nothing is drawn yet, the one last shown or set.
    fn narrow_half(&mut self, window: &Window, cx: &App) -> Half {
        match self.focused_part(window, cx) {
            Some(EditorPart::Form) => self.half = Half::Form,
            Some(EditorPart::Name | EditorPart::Filter | EditorPart::EntryList) => {
                self.half = Half::List;
            }
            None => {}
        }
        self.half
    }

    /// Goes back to the list from the form that a narrow Library shows in its place.
    fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected.filter(|index| self.shown(cx).contains(index));
        match row {
            Some(index) => window.focus(&self.entries[index].focus, cx),
            None => self.focus_filter(window, cx),
        }
        self.half = Half::List;
        cx.notify();
    }
}

impl Render for WorldBookEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut to_list = None;
        let body = if self.expanded(cx) {
            room()
                .track_focus(&self.form.focus)
                .p(PADDING)
                .child(self.form.content.clone())
        } else {
            match Layout::of(window, cx) {
                Layout::Wide => room()
                    .flex_row()
                    .child(
                        self.entry_column(cx)
                            .h_full()
                            .w(LIST_WIDTH)
                            .flex_shrink_0()
                            .pr_0(),
                    )
                    .child(self.form_column(cx).min_w_0().h_full()),
                Layout::Narrow => match self.narrow_half(window, cx) {
                    Half::List => {
                        // Under the head's handle, which shows the Name field when it is refused.
                        page("world-book-entries", &self.head.page, self.entry_column(cx))
                    }
                    Half::Form => {
                        to_list = Some(self.to_list_button(cx));
                        self.form_column(cx)
                    }
                },
            }
        };
        let alone = to_list.is_some();
        editor_page(
            WORLD_BOOK_EDITOR_SELECTOR,
            &self.head,
            body,
            None,
            to_list,
            cx,
        )
        .when(alone, |page| {
            page.key_context(LIBRARY_DETAIL_VIEW_CONTEXT)
                .on_action(cx.listener(|editor, _: &CloseDetail, window, cx| {
                    editor.show_list(window, cx);
                }))
        })
        .on_action(cx.listener(|editor, _: &NewItem, window, cx| {
            editor.new_entry(window, cx);
        }))
    }
}

/// The key fields' selectors, which the form builds its chip fields with.
fn key_selectors() -> (ChipSelectors, ChipSelectors) {
    (
        ChipSelectors {
            input: ENTRY_KEYS_SELECTOR,
            chip: key_chip_selector,
        },
        ChipSelectors {
            input: ENTRY_SECONDARY_KEYS_SELECTOR,
            chip: secondary_chip_selector,
        },
    )
}
