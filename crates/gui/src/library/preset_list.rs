//! The Sampling presets row list: a virtualized list in name order with a filter, a keyboard
//! cursor, inline rename and a context menu per row.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{App, Context, Pixels, Role, Window, div, prelude::*};
use gpui_component::ActiveTheme as _;
use uuid::Uuid;

use super::row_list::{ListedRow, MenuEntry, RowKind, RowList};
use super::{DuplicateItem, Layout, Library, LibraryEvent, NewItem, PresetRequest};
use crate::composer_chips::sampling_summary;

pub const PRESET_RENAME_ERROR_SELECTOR: &str = "library-preset-rename-error";
pub(super) const DEFAULT_PRESET_KEPT: &str = "The Default preset cannot be deleted";

/// Names a preset's row so headless tests can find it.
pub fn preset_row_selector(id: Uuid) -> String {
    format!("library-sampling-preset-{id}")
}

pub(super) type PresetList = RowList<SamplingPreset>;

impl ListedRow for SamplingPreset {
    fn id(&self) -> Uuid {
        self.id
    }

    fn name(&self) -> &str {
        &self.name
    }
}

fn preset_row_menu(id: Uuid) -> Vec<MenuEntry> {
    vec![
        MenuEntry::new("Edit\u{2026}", Library::edit_preset),
        MenuEntry::new("Rename", Library::begin_rename),
        MenuEntry::new("Duplicate", |library, id, _, cx| {
            library.duplicate_preset(id, cx);
        }),
        MenuEntry {
            disabled: id == DEFAULT_SAMPLING_PRESET_ID,
            ..MenuEntry::new("Delete", |library, id, _, cx| {
                library.delete_preset(id, cx);
            })
        },
    ]
}

static PRESET_ROWS: RowKind<SamplingPreset> = RowKind {
    list_id: "library-preset-list",
    rows_id: "library-preset-rows",
    stored: "sampling presets",
    rename_error_selector: PRESET_RENAME_ERROR_SELECTOR,
    rows: |library| &library.presets,
    rows_mut: |library| &mut library.presets,
    row_selector: preset_row_selector,
    row_label: |preset| preset.name.clone(),
    summary: |preset| sampling_summary(&preset.params),
    open: Library::open_preset_row,
    clicked: |library, id, click_count, layout, window, cx| {
        if layout == Layout::Narrow {
            library.open_preset_row(layout, window, cx);
        } else if click_count == 2 {
            library.edit_preset(id, window, cx);
        }
    },
    rename: Library::begin_rename,
    delete: |library, id, _, cx| library.delete_preset(id, cx),
    menu: preset_row_menu,
};

impl Library {
    /// The names the Sampling presets list shows, in order.
    pub fn preset_names(&self) -> Vec<String> {
        self.presets
            .shown()
            .map(|preset| preset.name.clone())
            .collect()
    }

    pub fn selected_preset(&self) -> Option<Uuid> {
        self.presets.selected().map(|preset| preset.id)
    }

    /// Why the last action on the selected preset did nothing.
    pub fn preset_note(&self) -> Option<&str> {
        self.presets.note.as_deref()
    }

    /// Why the name typed into the row being renamed was refused.
    pub fn rename_error(&self) -> Option<&str> {
        self.presets.renaming.as_ref()?.error.as_deref()
    }

    /// The id of the preset whose context menu is open.
    pub fn preset_menu(&self, cx: &App) -> Option<Uuid> {
        self.presets.open_menu(cx)
    }

    /// Shows the stored presets, or why they could not be read, and keeps the selection. If the
    /// selected preset was removed, the cursor stays at its former position, clamped to the list.
    pub(crate) fn show_presets(
        &mut self,
        listed: anyhow::Result<Vec<SamplingPreset>>,
        cx: &mut Context<Self>,
    ) {
        self.presets.show(listed);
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

    /// Enter on the list: the editor where the details are already on screen, and the details
    /// where they are not.
    fn open_preset_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.renaming.is_some() {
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
        let Some((id, name)) = self.presets.typed_name(cx) else {
            return;
        };
        cx.emit(LibraryEvent::SamplingPreset(PresetRequest::Rename {
            id,
            name,
        }));
    }

    /// Ends a rename the application accepted.
    pub(crate) fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_row_rename(&PRESET_ROWS, window, cx);
    }

    pub(crate) fn fail_rename(&mut self, message: String, cx: &mut Context<Self>) {
        if self.presets.fail_rename(message) {
            cx.notify();
        }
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

    pub(super) fn preset_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let note = self
            .presets
            .note
            .clone()
            .filter(|_| self.presets.status(PRESET_ROWS.stored).is_none());
        self.row_list(&PRESET_ROWS, width, layout, cx)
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

    /// Runs the list's own keys that work from anywhere in the Library, such as its filter.
    pub(super) fn on_preset_keys<E: InteractiveElement>(
        &self,
        element: E,
        cx: &Context<Self>,
    ) -> E {
        element
            .on_action(cx.listener(|library, _: &NewItem, window, cx| {
                if library.browsing_presets() {
                    library.new_preset(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, _, cx| {
                match library
                    .selected_preset()
                    .filter(|_| library.browsing_presets())
                {
                    Some(id) => library.duplicate_preset(id, cx),
                    None => cx.propagate(),
                }
            }))
    }
}
