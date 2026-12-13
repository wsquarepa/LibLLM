//! The Sampling presets row list: a virtualized list in name order with a filter, a keyboard
//! cursor, inline rename and a context menu per row.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{App, ClickEvent, Context, Div, Pixels, Point, Role, Stateful, Window, div, prelude::*};
use gpui_component::ActiveTheme as _;
use uuid::Uuid;

use super::row_list::RENAMABLE_ROW_HEIGHT;
use super::row_list::{RenamableList, RenamableRow, Row, RowListView, menu_item, renamable_row};
use super::{DuplicateItem, Layout, Library, LibraryEvent, NewItem, PresetRequest};
use crate::composer_chips::sampling_summary;
use crate::keyboard::CursorDirection;

pub const PRESET_RENAME_ERROR_SELECTOR: &str = "library-preset-rename-error";
/// The title of the toast about a name that was not stored once its row is left.
pub(super) const PRESET_NOT_RENAMED: &str = "Could not rename the preset";
pub(super) const DEFAULT_PRESET_KEPT: &str = "The Default preset cannot be deleted";

/// What the list holds, as its status line names it.
const PRESETS: &str = "sampling presets";

/// Names a preset's row so headless tests can find it.
pub fn preset_row_selector(id: Uuid) -> String {
    format!("library-sampling-preset-{id}")
}

impl Row for SamplingPreset {
    fn id(&self) -> Uuid {
        self.id
    }

    fn name(&self) -> &str {
        &self.name
    }
}

pub(super) type PresetList = RenamableList<SamplingPreset>;

impl Library {
    /// The names the Sampling presets list shows, in order.
    pub fn preset_names(&self) -> Vec<String> {
        self.presets
            .rows
            .shown()
            .map(|preset| preset.name.clone())
            .collect()
    }

    pub fn selected_preset(&self) -> Option<Uuid> {
        self.presets.rows.selected().map(|preset| preset.id)
    }

    /// Why the last action on the selected preset did nothing.
    pub fn preset_note(&self) -> Option<&str> {
        self.presets.note.as_deref()
    }

    /// Why the name typed into the row being renamed was refused.
    pub fn rename_error(&self) -> Option<&str> {
        self.presets.rename_error()
    }

    /// The id of the preset whose context menu is open.
    pub fn preset_menu(&self, cx: &App) -> Option<Uuid> {
        self.presets.rows.menu_open_for(cx)
    }

    /// Shows the stored presets, or why they could not be read, and keeps the selection. If the
    /// selected preset was removed, the cursor stays at its former position, clamped to the list.
    pub(crate) fn show_presets(
        &mut self,
        listed: anyhow::Result<Vec<SamplingPreset>>,
        cx: &mut Context<Self>,
    ) {
        self.presets
            .rows
            .relist(listed.map_err(|error| format!("{error:#}")));
        cx.notify();
    }

    /// Puts the cursor on the preset, or on the first row when the filter hides it.
    pub(crate) fn select_preset(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.presets.select_id(id);
        cx.notify();
    }

    pub(super) fn filter_presets(&mut self, query: String, cx: &mut Context<Self>) {
        self.presets.filter(query, cx);
        cx.notify();
    }

    fn move_preset_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if self.presets.is_renaming() {
            cx.propagate();
            return;
        }
        if self.presets.step(direction).is_some() {
            cx.notify();
        }
    }

    /// Enter on the list: the editor where the details are already on screen, and the details
    /// where they are not.
    fn open_preset_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.is_renaming() {
            return;
        }
        let Some(id) = self.selected_preset() else {
            return;
        };
        match layout {
            Layout::Narrow => {
                self.detail_view = true;
                window.focus(&self.back_focus, cx);
                cx.notify();
            }
            Layout::Wide => self.edit_preset(id, window, cx),
        }
    }

    fn click_preset(
        &mut self,
        id: Uuid,
        click_count: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.presets.is_renaming_row(id) {
            return;
        }
        self.presets.drop_rename();
        self.select_preset(id, cx);
        window.focus(&self.presets.rows.focus, cx);
        if layout == Layout::Narrow {
            self.open_preset_row(layout, window, cx);
        } else if click_count == 2 {
            self.edit_preset(id, window, cx);
        }
    }

    /// Replaces the row's name with an input holding it. Enter commits and Escape cancels.
    pub(super) fn begin_rename(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .presets
            .begin_rename(id, Self::commit_rename, window, cx)
        {
            self.detail_view = false;
            cx.notify();
        }
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        if let Some((id, name)) = self.presets.typed_name(cx) {
            cx.emit(LibraryEvent::SamplingPreset(PresetRequest::Rename {
                id,
                name,
            }));
        }
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.end_rename(window, cx) {
            cx.notify();
        }
    }

    /// Ends the rename of the preset `id` to `name`, which was stored, with the cursor on it. A
    /// name typed since stays as it is.
    pub(crate) fn preset_renamed(
        &mut self,
        id: Uuid,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.presets.finish_rename(id, name, window, cx) {
            self.select_preset(id, cx);
        }
    }

    pub(crate) fn fail_rename(
        &mut self,
        id: Uuid,
        name: &str,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.presets
            .fail_rename(id, name, PRESET_NOT_RENAMED, reason, window, cx);
        cx.notify();
    }

    pub(super) fn duplicate_preset(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::SamplingPreset(PresetRequest::Duplicate(id)));
    }

    pub(super) fn delete_preset(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if id == DEFAULT_SAMPLING_PRESET_ID {
            self.presets.note = Some(DEFAULT_PRESET_KEPT.into());
            cx.notify();
            return;
        }
        cx.emit(LibraryEvent::SamplingPreset(PresetRequest::Delete(id)));
    }

    fn show_row_menu(
        &mut self,
        id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.presets.settle(cx);
        self.select_preset(id, cx);
        window.focus(&self.presets.rows.focus, cx);
        let item = menu_item(id, cx);
        let items = vec![
            item("Edit\u{2026}", Library::edit_preset),
            item("Rename", Library::begin_rename),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_preset(id, cx);
            }),
            item("Delete", |library, id, _, cx| library.delete_preset(id, cx))
                .disabled(id == DEFAULT_SAMPLING_PRESET_ID),
        ];
        self.presets.rows.open_menu(id, position, items, window, cx);
        cx.notify();
    }

    pub(super) fn preset_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        // The note belongs to a row, so it goes with the rows when the list shows none.
        let note = self
            .presets
            .note
            .clone()
            .filter(|_| self.presets.rows.status(PRESETS).is_none());
        RowListView {
            id: "library-preset-list",
            rows_id: "library-preset-rows",
            list: &self.presets.rows,
            kind: PRESETS,
            row_height: |_, _| RENAMABLE_ROW_HEIGHT,
            row: Self::preset_row,
            move_cursor: Self::move_preset_cursor,
            open: Self::open_preset_row,
            rename: Self::begin_rename,
            delete: |library, id, _, cx| library.delete_preset(id, cx),
            show_menu: Self::show_row_menu,
            state: |library| &library.presets.rows,
        }
        .render(self, width, layout, cx)
        .when_some(note, |list, note| {
            list.child(
                div()
                    .id("library-preset-note")
                    .role(Role::Status)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
        })
    }

    fn preset_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let preset = self.presets.rows.at(position)?;
        let id = preset.id;
        let row = RenamableRow {
            selector: preset_row_selector(id),
            label: preset.name.clone(),
            summary: sampling_summary(&preset.params),
            error_selector: PRESET_RENAME_ERROR_SELECTOR,
            show_menu: Self::show_row_menu,
            cancel: Self::cancel_rename,
        };
        Some(
            renamable_row(&self.presets, position, row, cx)?.on_click(cx.listener(
                move |library, event: &ClickEvent, window, cx| {
                    library.click_preset(id, event.click_count(), layout, window, cx);
                },
            )),
        )
    }

    /// Runs the row lists' own keys that work from anywhere in the Library, such as its filter.
    pub(super) fn on_row_list_keys<E: InteractiveElement>(
        &self,
        element: E,
        cx: &Context<Self>,
    ) -> E {
        element
            .on_action(cx.listener(|library, _: &NewItem, window, cx| {
                if library.browsing_presets() {
                    library.new_preset(window, cx);
                } else if library.browsing_global_presets(cx) {
                    library.new_browsed_global_preset(window, cx);
                } else if library.browsing_system_prompts() {
                    library.new_system_prompt(window, cx);
                } else if library.browsing_regex_rules() {
                    library.new_regex_rule(window, cx);
                } else if library.browsing_macros() {
                    library.new_macro(super::Arrival::List, window, cx);
                } else if library.browsing_world_books() {
                    library.new_world_book(window, cx);
                } else if library.browsing_characters() {
                    library.new_character(window, cx);
                } else if library.browsing_personas() {
                    library.new_persona(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, window, cx| {
                if library.browsing_characters() || library.browsing_personas() {
                    library.duplicate_card_at_cursor(cx);
                    return;
                }
                if library.browsing_global_presets(cx) {
                    library.duplicate_browsed_global_preset(cx);
                    return;
                }
                if library.browsing_system_prompts() {
                    if let Some(entry) = library.system_prompts.rows.selected() {
                        library.duplicate_system_prompt(entry.prompt.id, window, cx);
                    }
                    return;
                }
                if library.browsing_macros() {
                    library.duplicate_selected_macro(window, cx);
                    return;
                }
                let preset = library
                    .selected_preset()
                    .filter(|_| library.browsing_presets());
                let rule = library
                    .selected_regex_rule()
                    .filter(|_| library.browsing_regex_rules());
                let book = library
                    .selected_world_book()
                    .filter(|_| library.browsing_world_books());
                match (preset, rule, book) {
                    (Some(id), _, _) => library.duplicate_preset(id, cx),
                    (None, Some(id), _) => library.duplicate_regex_rule(id, cx),
                    (None, None, Some(id)) => library.duplicate_world_book(id, cx),
                    (None, None, None) => cx.propagate(),
                }
            }))
    }
}
