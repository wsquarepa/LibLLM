//! The instruct, context and reasoning preset row lists: a virtualized list in name order with a
//! filter, a keyboard cursor, inline rename, a context menu per row, and the badges that say which
//! preset Settings uses and which ship with the app. Every kind runs through [`LibraryPreset`].

use adamantine_app::preset_store::{GlobalPreset, Origin, PresetEntry};
use adamantine_core::preset::{InstructPreset, NamedPreset};
use gpui::{
    AppContext as _, ClickEvent, Context, Div, Pixels, Point, Role, Stateful, Subscription, Window,
    div, prelude::*,
};
use gpui_component::ActiveTheme as _;
use uuid::Uuid;

use super::editing::EditorForm;
use super::instruct_editor::InstructEditor;
use super::row_list::{RenamableList, RenamableRow, Row, RowListView, menu_item, renamable_row};
use super::{Kind, Layout, Library, LibraryEvent};
use crate::keyboard::CursorDirection;

pub const GLOBAL_PRESET_RENAME_ERROR_SELECTOR: &str = "library-global-preset-rename-error";

const BADGE_SEPARATOR: &str = ", ";

/// Names a preset's row so headless tests can find it.
pub fn global_preset_row_selector(kind: Kind, id: Uuid) -> String {
    format!("library-{}-{id}", kind.key())
}

impl<T: NamedPreset> Row for PresetEntry<T> {
    fn id(&self) -> Uuid {
        self.id
    }

    fn name(&self) -> &str {
        self.preset.name()
    }
}

pub(crate) type PresetShelf<T> = RenamableList<PresetEntry<T>>;

/// What a save stores. `id` is `None` for a preset that does not exist yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GlobalDraft<T> {
    pub(crate) id: Option<Uuid>,
    pub(crate) preset: T,
}

/// A change to the stored presets of one kind that the user asked for.
pub(crate) enum GlobalPresetChange<T> {
    /// Answered by [`Library::global_preset_saved`] or [`Library::draft_save_failed`].
    Save(GlobalDraft<T>),
    /// Answered by [`Library::finish_global_rename`] or [`Library::fail_global_rename`].
    Rename {
        id: Uuid,
        name: String,
    },
    Duplicate(Uuid),
    /// Delete the preset once the user confirms it.
    Delete(Uuid),
}

/// A global preset kind (ADR-0029) the Library lists and edits.
pub(crate) trait LibraryPreset: GlobalPreset + Default + Send + 'static {
    const LIBRARY_KIND: Kind;
    /// What the list holds, in lower case, as its status line names it.
    const PLURAL: &'static str;
    /// Why the kind's built-in default has no Delete.
    const DEFAULT_KEPT: &'static str;

    fn shelf(library: &Library) -> &PresetShelf<Self>;
    fn shelf_mut(library: &mut Library) -> &mut PresetShelf<Self>;
    fn request(change: GlobalPresetChange<Self>) -> LibraryEvent;
    /// The kind's editor, open on `draft`, with the subscription that carries out what it asks.
    fn form(
        library: &mut Library,
        draft: GlobalDraft<Self>,
        window: &mut Window,
        cx: &mut Context<Library>,
    ) -> (EditorForm, Subscription);
}

impl LibraryPreset for InstructPreset {
    const LIBRARY_KIND: Kind = Kind::InstructPreset;
    const PLURAL: &'static str = "instruct presets";
    const DEFAULT_KEPT: &'static str = "The built-in instruct default cannot be deleted";

    fn shelf(library: &Library) -> &PresetShelf<Self> {
        &library.instruct
    }

    fn shelf_mut(library: &mut Library) -> &mut PresetShelf<Self> {
        &mut library.instruct
    }

    fn request(change: GlobalPresetChange<Self>) -> LibraryEvent {
        LibraryEvent::InstructPreset(change)
    }

    fn form(
        library: &mut Library,
        draft: GlobalDraft<Self>,
        window: &mut Window,
        cx: &mut Context<Library>,
    ) -> (EditorForm, Subscription) {
        let form = cx.new(|cx| InstructEditor::new(draft, window, cx));
        let subscription = library.subscribe_to_form(&form, window, cx);
        (EditorForm::Instruct(form), subscription)
    }
}

/// The badges of `entry`, in the order the row and the detail panel show them.
pub(super) fn badges<T>(entry: &PresetEntry<T>) -> Vec<&'static str> {
    let origin = match entry.origin {
        Origin::Authored => None,
        Origin::BuiltIn => Some("Built-in"),
        Origin::EditedBuiltIn => Some("Built-in \u{b7} edited"),
    };
    [
        entry.default.then_some("Default"),
        origin,
        entry.locked.then_some("Locked"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Why the preset cannot be deleted, for the kind's default and its locked preset.
pub(super) fn kept_reason<T: LibraryPreset>(entry: &PresetEntry<T>) -> Option<&'static str> {
    if entry.locked {
        Some("A locked preset cannot be changed or deleted")
    } else if entry.id == T::DEFAULT_ID {
        Some(T::DEFAULT_KEPT)
    } else {
        None
    }
}

impl Library {
    /// The rows the Instruct presets list shows, in order: each name with its badges.
    pub fn instruct_preset_rows(&self) -> Vec<String> {
        self.instruct.rows.shown().map(row_label).collect()
    }

    pub fn selected_instruct_preset(&self) -> Option<Uuid> {
        self.instruct.rows.selected().map(|entry| entry.id)
    }

    /// Why the last action on the selected instruct preset did nothing.
    pub fn instruct_preset_note(&self) -> Option<&str> {
        self.instruct.note.as_deref()
    }

    /// Why the name typed into the instruct preset row being renamed was refused.
    pub fn instruct_rename_error(&self) -> Option<&str> {
        self.instruct.rename_error()
    }

    /// The name of preset `id` of kind `T`, and, when it is the one Settings uses, the name of the
    /// kind's default that takes its place once it is deleted. `None` while it is not listed.
    pub(crate) fn global_preset_deletion<T: LibraryPreset>(
        &self,
        id: Uuid,
    ) -> Option<(String, Option<String>)> {
        let rows = &T::shelf(self).rows;
        let entry = rows.get(id)?;
        let fallback = entry
            .default
            .then(|| rows.get(T::DEFAULT_ID))
            .flatten()
            .map(|default| default.preset.name().to_owned());
        Some((entry.preset.name().to_owned(), fallback))
    }

    /// Shows the stored presets of kind `T`, or why they could not be read, and keeps the
    /// selection as [`RowList::relist`](super::row_list::RowList::relist) does.
    pub(crate) fn show_global_presets<T: LibraryPreset>(
        &mut self,
        listed: anyhow::Result<Vec<PresetEntry<T>>>,
        cx: &mut Context<Self>,
    ) {
        T::shelf_mut(self)
            .rows
            .relist(listed.map_err(|error| format!("{error:#}")));
        cx.notify();
    }

    /// Puts the cursor on the preset, or on the first row when the filter hides it.
    pub(crate) fn select_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        T::shelf_mut(self).select_id(id);
        cx.notify();
    }

    pub(super) fn filter_global_presets<T: LibraryPreset>(
        &mut self,
        query: String,
        cx: &mut Context<Self>,
    ) {
        T::shelf_mut(self).filter(query, cx);
        cx.notify();
    }

    fn move_global_cursor<T: LibraryPreset>(
        &mut self,
        direction: CursorDirection,
        cx: &mut Context<Self>,
    ) {
        let shelf = T::shelf_mut(self);
        if shelf.is_renaming() {
            cx.propagate();
            return;
        }
        if shelf.step(direction).is_some() {
            cx.notify();
        }
    }

    /// Enter on the list: the editor where the details are already on screen, and the details
    /// where they are not.
    fn open_global_row<T: LibraryPreset>(
        &mut self,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shelf = T::shelf(self);
        if shelf.is_renaming() {
            return;
        }
        let Some(id) = shelf.rows.selected().map(|entry| entry.id) else {
            return;
        };
        match layout {
            Layout::Narrow => {
                self.detail_view = true;
                window.focus(&self.back_focus, cx);
                cx.notify();
            }
            Layout::Wide => self.edit_global_preset::<T>(id, window, cx),
        }
    }

    fn click_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        click_count: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shelf = T::shelf_mut(self);
        if shelf.is_renaming_row(id) {
            return;
        }
        shelf.drop_rename();
        self.select_global_preset::<T>(id, cx);
        window.focus(&T::shelf(self).rows.focus, cx);
        if layout == Layout::Narrow {
            self.open_global_row::<T>(layout, window, cx);
        } else if click_count == 2 {
            self.edit_global_preset::<T>(id, window, cx);
        }
    }

    /// Says on the row why a locked preset is left as it is, and returns whether it is locked.
    fn refuse_locked<T: LibraryPreset>(&mut self, id: Uuid, cx: &mut Context<Self>) -> bool {
        let shelf = T::shelf_mut(self);
        let Some(reason) = shelf
            .rows
            .get(id)
            .filter(|entry| entry.locked)
            .and_then(kept_reason)
        else {
            return false;
        };
        shelf.note = Some(reason.into());
        cx.notify();
        true
    }

    /// Replaces the row's name with an input holding it. Enter commits and Escape cancels.
    fn begin_global_rename<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_locked::<T>(id, cx) {
            return;
        }
        if T::shelf_mut(self).begin_rename(id, Self::commit_global_rename::<T>, window, cx) {
            self.detail_view = false;
            cx.notify();
        }
    }

    fn commit_global_rename<T: LibraryPreset>(&mut self, cx: &mut Context<Self>) {
        if let Some((id, name)) = T::shelf(self).typed_name(cx) {
            cx.emit(T::request(GlobalPresetChange::Rename { id, name }));
        }
    }

    /// Ends a rename the application accepted, or one the user cancelled.
    pub(crate) fn finish_global_rename<T: LibraryPreset>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if T::shelf_mut(self).end_rename(window, cx) {
            cx.notify();
        }
    }

    pub(crate) fn fail_global_rename<T: LibraryPreset>(
        &mut self,
        message: String,
        cx: &mut Context<Self>,
    ) {
        if T::shelf_mut(self).fail_rename(message) {
            cx.notify();
        }
    }

    pub(super) fn duplicate_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        cx.emit(T::request(GlobalPresetChange::Duplicate(id)));
    }

    /// Asks to delete the preset, or says on the row why it cannot be.
    pub(super) fn delete_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let shelf = T::shelf_mut(self);
        if let Some(reason) = shelf.rows.get(id).and_then(kept_reason) {
            shelf.note = Some(reason.into());
            cx.notify();
            return;
        }
        cx.emit(T::request(GlobalPresetChange::Delete(id)));
    }

    fn show_global_menu<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        T::shelf_mut(self).settle(cx);
        self.select_global_preset::<T>(id, cx);
        window.focus(&T::shelf(self).rows.focus, cx);
        let Some(entry) = T::shelf(self).rows.get(id) else {
            return;
        };
        let locked = entry.locked;
        let kept = kept_reason(entry).is_some();
        let item = menu_item(id, cx);
        let items = vec![
            item("Edit\u{2026}", Library::edit_global_preset::<T>).disabled(locked),
            item("Rename", Library::begin_global_rename::<T>).disabled(locked),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_global_preset::<T>(id, cx);
            }),
            item("Delete", |library, id, _, cx| {
                library.delete_global_preset::<T>(id, cx);
            })
            .disabled(kept),
        ];
        T::shelf_mut(self)
            .rows
            .open_menu(id, position, items, window, cx);
        cx.notify();
    }

    pub(super) fn global_preset_list<T: LibraryPreset>(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<T> {
        let shelf = T::shelf(self);
        // The note belongs to a row, so it goes with the rows when the list shows none.
        let note = shelf
            .note
            .clone()
            .filter(|_| shelf.rows.status(T::PLURAL).is_none());
        RowListView {
            id: "library-global-preset-list",
            rows_id: "library-global-preset-rows",
            list: &shelf.rows,
            kind: T::PLURAL,
            row_height: |library, position| T::shelf(library).row_height(position),
            row: Self::global_preset_row::<T>,
            move_cursor: Self::move_global_cursor::<T>,
            open: Self::open_global_row::<T>,
            rename: Self::begin_global_rename::<T>,
            delete: |library, id, _, cx| library.delete_global_preset::<T>(id, cx),
            show_menu: Self::show_global_menu::<T>,
            state: |library| &T::shelf(library).rows,
        }
        .render(self, width, layout, cx)
        .when_some(note, |list, note| {
            list.child(
                div()
                    .id("library-global-preset-note")
                    .role(Role::Status)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
        })
    }

    fn global_preset_row<T: LibraryPreset>(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let shelf = T::shelf(self);
        let entry = shelf.rows.at(position)?;
        let id = entry.id;
        let row = RenamableRow {
            selector: global_preset_row_selector(T::LIBRARY_KIND, id),
            label: row_label(entry),
            summary: badges(entry).join(BADGE_SEPARATOR),
            error_selector: GLOBAL_PRESET_RENAME_ERROR_SELECTOR,
            show_menu: Self::show_global_menu::<T>,
            cancel: Self::finish_global_rename::<T>,
        };
        Some(
            renamable_row(shelf, position, row, cx)?.on_click(cx.listener(
                move |library, event: &ClickEvent, window, cx| {
                    library.click_global_preset::<T>(id, event.click_count(), layout, window, cx);
                },
            )),
        )
    }
}

/// A row's accessible name: the preset's name, then its badges.
fn row_label<T: NamedPreset>(entry: &PresetEntry<T>) -> String {
    let badges = badges(entry);
    if badges.is_empty() {
        entry.preset.name().to_owned()
    } else {
        format!("{}, {}", entry.preset.name(), badges.join(BADGE_SEPARATOR))
    }
}
