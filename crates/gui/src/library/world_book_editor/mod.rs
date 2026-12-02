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
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::ActiveTheme as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::{h_flex, v_flex};
use thiserror::Error;

use super::NewItem;
use super::editing::EditorEvent;
use super::world_book_draft::{WorldBookDraft, entry_label, entry_matches, never_activates_hint};
use crate::chip_field::{ChipField, ChipSelectors, ChipsChanged};
use crate::long_text::{ExpandLongText, LongTextEvent, LongTextField};
use crate::ordered_list::{OrderedList, RowMoved};

pub const WORLD_BOOK_EDITOR_NAME_SELECTOR: &str = "world-book-editor-name";
pub const WORLD_BOOK_EDITOR_ERROR_SELECTOR: &str = "world-book-editor-error";
pub const WORLD_BOOK_EDITOR_NAME_ERROR_SELECTOR: &str = "world-book-editor-name-error";
pub const WORLD_BOOK_EDITOR_SAVE_SELECTOR: &str = "world-book-editor-save";
pub const WORLD_BOOK_EDITOR_CANCEL_SELECTOR: &str = "world-book-editor-cancel";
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

/// Names one of the selected entry's key chips so headless tests can find it.
pub fn key_chip_selector(index: usize) -> String {
    format!("world-book-entry-key-{index}")
}

fn secondary_chip_selector(index: usize) -> String {
    format!("world-book-entry-secondary-key-{index}")
}

/// Where the keyboard focus is in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorPart {
    Name,
    Filter,
    EntryList,
    Form,
}

/// Why a draft cannot be saved: a number the form holds is not one.
#[derive(Clone, Copy, Debug, Error)]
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
}

pub struct WorldBookEditor {
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: WorldBookDraft,
    name: Entity<InputState>,
    filter: Entity<InputState>,
    list: Entity<OrderedList>,
    list_focus: FocusHandle,
    /// Scrolls the entry rows, which the ordered list draws.
    list_scroll: ScrollHandle,
    entries: Vec<EditorEntry>,
    selected: Option<usize>,
    form: EntryForm,
    /// Why the last save was refused, shown at the foot, unless it was the name.
    error: Option<SharedString>,
    /// Why the last save refused the name, shown at the Name field.
    name_error: Option<SharedString>,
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
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("World book name"));
        name.update(cx, |name, cx| {
            name.set_value(original.name.clone(), window, cx)
        });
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
            cx.subscribe(&name, |editor, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.clear_error(cx);
                }
            }),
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
            name,
            filter,
            list,
            list_focus,
            list_scroll: ScrollHandle::new(),
            entries,
            selected,
            form,
            error: None,
            name_error: None,
            _subscriptions: subscriptions,
        };
        editor.load_form(window, cx);
        editor
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, which the breadcrumb and the unsaved-changes guard use.
    pub(super) fn title(&self) -> &str {
        &self.original.name
    }

    /// The text the Name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// Why the last save was refused, unless it was the name.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Why the last save refused the name.
    pub fn name_error(&self) -> Option<&str> {
        self.name_error.as_deref()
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

    /// What the selected entry's secondary key chips announce.
    pub fn secondary_key_labels(&self, cx: &App) -> Vec<String> {
        self.form.secondary.read(cx).labels()
    }

    /// Whether the form shows Secondary keys, which only a selective entry has.
    pub fn secondary_shown(&self) -> bool {
        self.selected_data().is_some_and(|entry| entry.selective)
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
            (None, true) => Some("No entries. Add one with + New entry."),
            (None, false) => Some("No entry selected."),
        }
    }

    /// Whether the content field fills the editor.
    pub fn expanded(&self, cx: &App) -> bool {
        self.form.content.read(cx).is_expanded()
    }

    /// The live token count under the content field.
    pub fn token_line(&self, cx: &App) -> String {
        self.form.content.read(cx).token_line(cx)
    }

    /// Which part of the editor holds the keyboard focus.
    pub fn focused_part(&self, window: &Window, cx: &App) -> Option<EditorPart> {
        if self.name.read(cx).focus_handle(cx).is_focused(window) {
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

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name(cx) != self.original.name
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

    /// What the form spells, after making typed keys chips, or why its numbers cannot be saved,
    /// with the first entry holding a number that is not one selected to show it.
    pub(super) fn draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<WorldBookDraft, DraftError> {
        self.commit_pending(window, cx);
        if let Some((index, error)) = self
            .entries
            .iter()
            .enumerate()
            .find_map(|(index, entry)| Some((index, entry.unparsed.error()?)))
        {
            self.select(Some(index), window, cx);
            return Err(error);
        }
        Ok(WorldBookDraft {
            id: self.original.id,
            name: self.name(cx),
            entries: self.entries(),
        })
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Shows at the Name field why the name was refused, with the focus there to change it. An
    /// expanded content field hides the Name field, so it is collapsed first.
    pub(super) fn fail_name(
        &mut self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapse(window, cx);
        self.name_error = Some(message.into());
        self.name.update(cx, |name, cx| name.focus(window, cx));
        cx.notify();
    }

    fn clear_error(&mut self, cx: &mut Context<Self>) {
        let cleared = self.error.take().is_some() | self.name_error.take().is_some();
        if cleared {
            cx.notify();
        }
    }

    /// Leaves the expanded content field for the form. Returns whether it was expanded.
    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.form
            .content
            .update(cx, |content, cx| content.collapse(window, cx))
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
        self.form
            .title
            .update(cx, |title, cx| title.focus(window, cx));
        cx.notify();
    }

    /// Removes the selected entry, without asking, and selects its nearest shown neighbour. When
    /// the filter leaves nothing shown, nothing is selected and the filter takes the focus.
    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        self.entries.remove(index);
        let shown = self.shown(cx);
        self.selected = shown
            .iter()
            .copied()
            .find(|&shown| shown >= index)
            .or_else(|| shown.last().copied());
        self.load_form(window, cx);
        match self.selected.and_then(|index| self.entries.get(index)) {
            Some(entry) => window.focus(&entry.focus, cx),
            None if self.entries.is_empty() => window.focus(&self.name_focus(cx), cx),
            None => self
                .filter
                .update(cx, |filter, cx| filter.focus(window, cx)),
        }
        cx.notify();
    }

    fn title_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.form.title.read(cx).value().to_string();
        if let Some(entry) = self.selected_data_mut()
            && entry.title != text
        {
            entry.title = text;
            cx.notify();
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
        self.clear_error(cx);
        cx.notify();
    }

    /// Copies the key chips into the selected entry.
    fn sync_keys(&mut self, cx: &mut Context<Self>) {
        let keys = self.form.keys.read(cx).texts();
        let secondary = self.form.secondary.read(cx).texts();
        if let Some(entry) = self.selected_data_mut() {
            entry.keys = keys;
            entry.secondary_keys = secondary;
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
        }
        cx.notify();
    }

    fn render_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let wrapped = |selector: &'static str| div().debug_selector(move || selector.to_owned());
        h_flex()
            .gap_2()
            .justify_end()
            .child(
                wrapped(WORLD_BOOK_EDITOR_CANCEL_SELECTOR).child(
                    Button::new(WORLD_BOOK_EDITOR_CANCEL_SELECTOR)
                        .label("Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel))),
                ),
            )
            .child(
                wrapped(WORLD_BOOK_EDITOR_SAVE_SELECTOR).child(
                    Button::new(WORLD_BOOK_EDITOR_SAVE_SELECTOR)
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save))),
                ),
            )
    }
}

impl Render for WorldBookEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.expanded(cx);
        let body = if expanded {
            self.expanded_content().into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_h_0()
                .gap_4()
                .items_start()
                .child(self.entry_column(window, cx))
                .child(self.form_column(cx))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .gap_3()
            .when(expanded, |editor| {
                editor.capture_action(cx.listener(|editor, _: &Escape, window, cx| {
                    editor.collapse(window, cx);
                    cx.stop_propagation();
                }))
            })
            .on_action(cx.listener(|editor, _: &NewItem, window, cx| {
                editor.new_entry(window, cx);
            }))
            // The field toggles itself while it has the focus; anywhere else in the editor the
            // shortcut only collapses it.
            .on_action(cx.listener(|editor, _: &ExpandLongText, window, cx| {
                if !editor.collapse(window, cx) {
                    cx.propagate();
                }
            }))
            .child(body)
            .when_some(self.error.clone(), |editor, error| {
                editor.child(
                    div()
                        .id("world-book-editor-error")
                        .debug_selector(|| WORLD_BOOK_EDITOR_ERROR_SELECTOR.to_owned())
                        .role(gpui::Role::Alert)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(self.render_footer(cx))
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
