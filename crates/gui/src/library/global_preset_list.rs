//! The instruct, context and reasoning preset row lists: a virtualized list in name order with a
//! filter, a keyboard cursor, inline rename, a context menu per row, and the badges that say which
//! preset Settings uses and which ship with the app. Every kind runs through [`LibraryPreset`].

use adamantine_app::preset_store::{self, GlobalPreset, Origin, PresetEntry};
use adamantine_core::preset::{ContextPreset, InstructPreset, NamedPreset, ReasoningPreset};
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Pixels, Point, Role, SharedString, Stateful,
    Subscription, Window, div, prelude::*,
};
use gpui_component::ActiveTheme as _;
use uuid::Uuid;

use super::context_editor::ContextEditor;
use super::editing::{EditorForm, EditorId};
use super::instruct_editor::InstructEditor;
use super::preset_list::PRESET_NOT_RENAMED;
use super::reasoning_editor::ReasoningEditor;
use super::row_list::RENAMABLE_ROW_HEIGHT;
use super::row_list::{RenamableList, RenamableRow, Row, RowListView, menu_item, renamable_row};
use super::{Kind, Layout, Library, LibraryEvent};
use crate::keyboard::CursorDirection;

pub const GLOBAL_PRESET_RENAME_ERROR_SELECTOR: &str = "library-global-preset-rename-error";
pub const GLOBAL_PRESET_RESTORE_DELETED_SELECTOR: &str = "library-global-preset-restore-deleted";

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
#[derive(PartialEq)]
pub(crate) enum GlobalPresetChange<T> {
    /// Answered by [`Library::global_preset_saved`] or [`Library::draft_save_failed`].
    Save(EditorId, GlobalDraft<T>),
    /// Answered by [`Library::global_preset_renamed`] or [`Library::fail_global_rename`].
    Rename {
        id: Uuid,
        name: String,
    },
    Duplicate(Uuid),
    /// Delete the preset once the user confirms it.
    Delete(Uuid),
    /// Reset the built-in to its bundled copy once the user confirms it. Answered by
    /// [`Library::show_global_note`].
    Restore(Uuid),
    /// Store every deleted built-in again. Answered by [`Library::show_global_note`].
    RestoreDeleted,
    /// Write the preset to a file the user chooses.
    Export(Uuid),
}

/// A global preset kind (ADR-0029) the Library lists and edits.
pub(crate) trait LibraryPreset: GlobalPreset + Default + Send + 'static {
    const LIBRARY_KIND: Kind;
    /// What the list holds, in lower case, as its status line names it.
    const PLURAL: &'static str;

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

impl LibraryPreset for ContextPreset {
    const LIBRARY_KIND: Kind = Kind::ContextPreset;
    const PLURAL: &'static str = "context presets";

    fn shelf(library: &Library) -> &PresetShelf<Self> {
        &library.context
    }

    fn shelf_mut(library: &mut Library) -> &mut PresetShelf<Self> {
        &mut library.context
    }

    fn request(change: GlobalPresetChange<Self>) -> LibraryEvent {
        LibraryEvent::ContextPreset(change)
    }

    fn form(
        library: &mut Library,
        draft: GlobalDraft<Self>,
        window: &mut Window,
        cx: &mut Context<Library>,
    ) -> (EditorForm, Subscription) {
        let form = cx.new(|cx| ContextEditor::new(draft, window, cx));
        let subscription = library.subscribe_to_form(&form, window, cx);
        (EditorForm::Context(form), subscription)
    }
}

impl LibraryPreset for ReasoningPreset {
    const LIBRARY_KIND: Kind = Kind::ReasoningPreset;
    const PLURAL: &'static str = "reasoning presets";

    fn shelf(library: &Library) -> &PresetShelf<Self> {
        &library.reasoning
    }

    fn shelf_mut(library: &mut Library) -> &mut PresetShelf<Self> {
        &mut library.reasoning
    }

    fn request(change: GlobalPresetChange<Self>) -> LibraryEvent {
        LibraryEvent::ReasoningPreset(change)
    }

    fn form(
        library: &mut Library,
        draft: GlobalDraft<Self>,
        window: &mut Window,
        cx: &mut Context<Library>,
    ) -> (EditorForm, Subscription) {
        let form = cx.new(|cx| ReasoningEditor::new(draft, window, cx));
        let subscription = library.subscribe_to_form(&form, window, cx);
        (EditorForm::Reasoning(form), subscription)
    }
}

/// The badges of `entry`, in the order the row and the detail panel show them, where Settings
/// uses the preset `settings_default`.
pub(super) fn badges<T>(entry: &PresetEntry<T>, settings_default: Uuid) -> Vec<&'static str> {
    let origin = match entry.origin {
        Origin::Authored => None,
        Origin::BuiltIn => Some("Built-in"),
        Origin::EditedBuiltIn => Some("Built-in \u{b7} edited"),
    };
    [
        (entry.id == settings_default).then_some("Default"),
        origin,
        entry.locked.then_some("Locked"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Why the preset cannot be deleted, for the kind's default and its locked preset.
pub(super) fn kept_reason<T: LibraryPreset>(entry: &PresetEntry<T>) -> Option<SharedString> {
    if entry.locked {
        Some("A locked preset cannot be changed or deleted".into())
    } else if entry.id == T::DEFAULT_ID {
        Some(format!("The built-in {} default cannot be deleted", T::KIND).into())
    } else {
        None
    }
}

/// What a global preset list shows and says, for headless tests to read.
struct ShelfView<'a> {
    rows: Vec<String>,
    selected: Option<Uuid>,
    note: Option<&'a str>,
    rename_error: Option<&'a str>,
}

impl Library {
    /// The preset of kind `T` that Settings › Generation uses.
    pub(super) fn settings_default<T: LibraryPreset>(&self, cx: &App) -> Uuid {
        preset_store::settings_default(T::shelf(self).rows.all(), self.settings.read(cx).saved())
    }

    fn shelf_view<T: LibraryPreset>(&self, cx: &App) -> ShelfView<'_> {
        let shelf = T::shelf(self);
        let settings_default = self.settings_default::<T>(cx);
        ShelfView {
            rows: shelf
                .rows
                .shown()
                .map(|entry| row_label(entry, settings_default))
                .collect(),
            selected: shelf.rows.selected().map(|entry| entry.id),
            note: shelf.note.as_deref(),
            rename_error: shelf.rename_error(),
        }
    }

    /// The shelf of `kind`, or `None` when `kind` is not an instruct, context or reasoning
    /// preset list.
    fn global_shelf_view(&self, kind: Kind, cx: &App) -> Option<ShelfView<'_>> {
        match kind {
            Kind::InstructPreset => Some(self.shelf_view::<InstructPreset>(cx)),
            Kind::ContextPreset => Some(self.shelf_view::<ContextPreset>(cx)),
            Kind::ReasoningPreset => Some(self.shelf_view::<ReasoningPreset>(cx)),
            Kind::Character
            | Kind::Persona
            | Kind::WorldBook
            | Kind::SamplingPreset
            | Kind::SystemPrompt
            | Kind::RegexRule
            | Kind::Macro
            | Kind::Theme => None,
        }
    }

    /// The rows the list of global preset `kind` shows, in order: each name with its badges.
    pub fn global_preset_rows(&self, kind: Kind, cx: &App) -> Vec<String> {
        self.global_shelf_view(kind, cx)
            .map(|view| view.rows)
            .unwrap_or_default()
    }

    pub fn selected_global_preset(&self, kind: Kind, cx: &App) -> Option<Uuid> {
        self.global_shelf_view(kind, cx)?.selected
    }

    /// Why the last action on the selected preset of `kind` did nothing.
    pub fn global_preset_note(&self, kind: Kind, cx: &App) -> Option<&str> {
        self.global_shelf_view(kind, cx)?.note
    }

    /// Why the name typed into the row being renamed in the list of `kind` was refused.
    pub fn global_rename_error(&self, kind: Kind, cx: &App) -> Option<&str> {
        self.global_shelf_view(kind, cx)?.rename_error
    }

    /// Whether the list of an instruct, context or reasoning preset is on show, with no editor
    /// over it.
    pub(super) fn browsing_global_presets(&self, cx: &App) -> bool {
        self.editor.is_none() && self.global_shelf_view(self.kind, cx).is_some()
    }

    /// Starts a new preset in the global preset list being browsed.
    pub(super) fn new_browsed_global_preset(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.kind {
            Kind::InstructPreset => self.new_global_preset::<InstructPreset>(window, cx),
            Kind::ContextPreset => self.new_global_preset::<ContextPreset>(window, cx),
            Kind::ReasoningPreset => self.new_global_preset::<ReasoningPreset>(window, cx),
            Kind::Character
            | Kind::Persona
            | Kind::WorldBook
            | Kind::SamplingPreset
            | Kind::SystemPrompt
            | Kind::RegexRule
            | Kind::Macro
            | Kind::Theme => {}
        }
    }

    /// Duplicates the selected preset of the global preset list being browsed.
    pub(super) fn duplicate_browsed_global_preset(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_global_preset(self.kind, cx) else {
            return;
        };
        match self.kind {
            Kind::InstructPreset => self.duplicate_global_preset::<InstructPreset>(id, cx),
            Kind::ContextPreset => self.duplicate_global_preset::<ContextPreset>(id, cx),
            Kind::ReasoningPreset => self.duplicate_global_preset::<ReasoningPreset>(id, cx),
            Kind::Character
            | Kind::Persona
            | Kind::WorldBook
            | Kind::SamplingPreset
            | Kind::SystemPrompt
            | Kind::RegexRule
            | Kind::Macro
            | Kind::Theme => {}
        }
    }

    /// Whether a built-in of the global preset list being browsed is not stored, which is when
    /// Restore deleted built-ins is offered.
    pub(super) fn browsed_built_ins_missing(&self) -> bool {
        match self.kind {
            Kind::InstructPreset => self.built_ins_missing::<InstructPreset>(),
            Kind::ContextPreset => self.built_ins_missing::<ContextPreset>(),
            Kind::ReasoningPreset => self.built_ins_missing::<ReasoningPreset>(),
            Kind::Character
            | Kind::Persona
            | Kind::WorldBook
            | Kind::SamplingPreset
            | Kind::SystemPrompt
            | Kind::RegexRule
            | Kind::Macro
            | Kind::Theme => false,
        }
    }

    /// Asks to store the deleted built-ins of the global preset list being browsed again.
    pub(super) fn restore_browsed_deleted_built_ins(&mut self, cx: &mut Context<Self>) {
        match self.kind {
            Kind::InstructPreset => self.restore_deleted_built_ins::<InstructPreset>(cx),
            Kind::ContextPreset => self.restore_deleted_built_ins::<ContextPreset>(cx),
            Kind::ReasoningPreset => self.restore_deleted_built_ins::<ReasoningPreset>(cx),
            Kind::Character
            | Kind::Persona
            | Kind::WorldBook
            | Kind::SamplingPreset
            | Kind::SystemPrompt
            | Kind::RegexRule
            | Kind::Macro
            | Kind::Theme => {}
        }
    }

    /// Whether the list of kind `T` is read and holds no row for one of the kind's built-ins.
    fn built_ins_missing<T: LibraryPreset>(&self) -> bool {
        let rows = &T::shelf(self).rows;
        !rows.all().is_empty()
            && T::built_ins()
                .iter()
                .any(|built_in| rows.get(built_in.id).is_none())
    }

    fn restore_deleted_built_ins<T: LibraryPreset>(&mut self, cx: &mut Context<Self>) {
        cx.emit(T::request(GlobalPresetChange::RestoreDeleted));
    }

    /// Asks to reset built-in preset `id` to its bundled copy.
    pub(super) fn restore_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        cx.emit(T::request(GlobalPresetChange::Restore(id)));
    }

    /// Says under the list of kind `T` why a restore left presets as they were, or, with `None`,
    /// clears what was said.
    pub(crate) fn show_global_note<T: LibraryPreset>(
        &mut self,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        T::shelf_mut(self).note = note.map(Into::into);
        cx.notify();
    }

    /// The name of preset `id` of kind `T`. `None` while it is not listed.
    pub(crate) fn global_preset_name<T: LibraryPreset>(&self, id: Uuid) -> Option<String> {
        let entry = T::shelf(self).rows.get(id)?;
        Some(entry.preset.name().to_owned())
    }

    /// The name of preset `id` of kind `T`, and, when it is the one Settings uses, the name of the
    /// kind's default that takes its place once it is deleted. `None` while it is not listed.
    pub(crate) fn global_preset_deletion<T: LibraryPreset>(
        &self,
        id: Uuid,
        cx: &App,
    ) -> Option<(String, Option<String>)> {
        let rows = &T::shelf(self).rows;
        let entry = rows.get(id)?;
        let fallback = (id == self.settings_default::<T>(cx))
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
        shelf.note = Some(reason);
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

    fn cancel_global_rename<T: LibraryPreset>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if T::shelf_mut(self).end_rename(window, cx) {
            cx.notify();
        }
    }

    /// Ends the rename of the preset `id` to `name`, which was stored, with the cursor on it. A
    /// name typed since stays as it is.
    pub(crate) fn global_preset_renamed<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if T::shelf_mut(self).finish_rename(id, name, window, cx) {
            self.select_global_preset::<T>(id, cx);
        }
    }

    pub(crate) fn fail_global_rename<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        name: &str,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        T::shelf_mut(self).fail_rename(id, name, PRESET_NOT_RENAMED, reason, window, cx);
        cx.notify();
    }

    pub(super) fn duplicate_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        cx.emit(T::request(GlobalPresetChange::Duplicate(id)));
    }

    pub(super) fn export_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        cx.emit(T::request(GlobalPresetChange::Export(id)));
    }

    /// Asks to delete the preset, or says on the row why it cannot be.
    pub(super) fn delete_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let shelf = T::shelf_mut(self);
        if let Some(reason) = shelf.rows.get(id).and_then(kept_reason) {
            shelf.note = Some(reason);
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
        let edited_built_in = entry.origin == Origin::EditedBuiltIn;
        let item = menu_item(id, cx);
        let mut items = vec![
            item("Edit\u{2026}", Library::edit_global_preset::<T>).disabled(locked),
            item("Rename", Library::begin_global_rename::<T>).disabled(locked),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_global_preset::<T>(id, cx);
            }),
            item("Export\u{2026}", |library, id, _, cx| {
                library.export_global_preset::<T>(id, cx);
            }),
        ];
        if edited_built_in {
            items.push(item("Restore built-in", |library, id, _, cx| {
                library.restore_global_preset::<T>(id, cx);
            }));
        }
        items.push(
            item("Delete", |library, id, _, cx| {
                library.delete_global_preset::<T>(id, cx);
            })
            .disabled(kept),
        );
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
            row_height: |_, _| RENAMABLE_ROW_HEIGHT,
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
        let settings_default = self.settings_default::<T>(cx);
        let row = RenamableRow {
            selector: global_preset_row_selector(T::LIBRARY_KIND, id),
            label: row_label(entry, settings_default),
            summary: badges(entry, settings_default).join(BADGE_SEPARATOR),
            error_selector: GLOBAL_PRESET_RENAME_ERROR_SELECTOR,
            show_menu: Self::show_global_menu::<T>,
            cancel: Self::cancel_global_rename::<T>,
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
fn row_label<T: NamedPreset>(entry: &PresetEntry<T>, settings_default: Uuid) -> String {
    let badges = badges(entry, settings_default);
    if badges.is_empty() {
        entry.preset.name().to_owned()
    } else {
        format!("{}, {}", entry.preset.name(), badges.join(BADGE_SEPARATOR))
    }
}
