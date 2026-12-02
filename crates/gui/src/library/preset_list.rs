//! The Sampling presets row list: a virtualized list in name order with a filter, a keyboard
//! cursor, inline rename and a context menu per row.

use std::rc::Rc;

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{
    App, ClickEvent, Context, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString,
    Window, div, prelude::*, size,
};
use gpui_component::input::{Escape, Input};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, v_flex, v_virtual_list};
use uuid::Uuid;

use super::row_list::{ListedRow, RowList};
use super::{
    DeleteItem, DuplicateItem, EMPTY_SELECTOR, Layout, Library, LibraryEvent, NewItem, OpenCard,
    PresetRequest, RenameItem, ShowItemMenu,
};
use crate::composer_chips::sampling_summary;
use crate::keyboard::{
    CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::theme;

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
        let position = self.presets.position_of(id);
        self.presets
            .select(position.or_else(|| self.presets.first()));
        cx.notify();
    }

    pub(super) fn filter_presets(&mut self, query: String, cx: &mut Context<Self>) {
        self.presets.filter(query, cx);
        cx.notify();
    }

    fn move_preset_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if self.presets.renaming.is_some() {
            cx.propagate();
            return;
        }
        let count = self.presets.filtered.len();
        if let Some(position) = cursor_index(self.presets.cursor, count, direction) {
            self.presets.select(Some(position));
            cx.notify();
        }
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

    fn click_preset(
        &mut self,
        id: Uuid,
        click_count: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .presets
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return;
        }
        self.presets.renaming = None;
        self.select_preset(id, cx);
        window.focus(&self.presets.focus, cx);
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
        if self.presets.end_rename(window, cx) {
            cx.notify();
        }
    }

    pub(crate) fn fail_rename(&mut self, message: String, cx: &mut Context<Self>) {
        if self.presets.fail_rename(message) {
            cx.notify();
        }
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.end_rename(window, cx) {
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

    fn show_row_menu(
        &mut self,
        id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.presets.settle(cx);
        self.select_preset(id, cx);
        window.focus(&self.presets.focus, cx);
        let library = cx.weak_entity();
        let item =
            move |label: &'static str,
                  run: fn(&mut Library, Uuid, &mut Window, &mut Context<Library>)| {
                let library = library.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    library
                        .update(cx, |library, cx| run(library, id, window, cx))
                        .ok();
                })
            };
        let items = vec![
            item("Edit\u{2026}", Library::edit_preset),
            item("Rename", Library::begin_rename),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_preset(id, cx);
            }),
            item("Delete", |library, id, _, cx| library.delete_preset(id, cx))
                .disabled(id == DEFAULT_SAMPLING_PRESET_ID),
        ];
        self.presets.menu_row = Some(id);
        self.presets
            .row_menu
            .update(cx, |menu, cx| menu.open(position, items, window, cx));
        cx.notify();
    }

    pub(super) fn preset_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = self.presets.filtered.len();
        let list = v_flex()
            .id("library-preset-list")
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.presets.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label(self.kind.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|library, _: &PreviousItem, _, cx| {
                library.move_preset_cursor(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, _, cx| {
                library.move_preset_cursor(CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                library.open_preset_row(layout, window, cx);
            }))
            .on_action(cx.listener(|library, _: &RenameItem, window, cx| {
                if let Some(id) = library.selected_preset() {
                    library.begin_rename(id, window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &DeleteItem, _, cx| {
                if let Some(id) = library.selected_preset() {
                    library.delete_preset(id, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &ShowItemMenu, window, cx| {
                if let Some(position) = library.presets.cursor
                    && let Some(id) = library.selected_preset()
                {
                    let at = library.presets.menu_position(position);
                    library.show_row_menu(id, at, window, cx);
                }
            }));

        if let Some(status) = self.presets.status("sampling presets") {
            return list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        }

        let sizes = (0..count)
            .map(|position| size(width, self.presets.row_height(position)))
            .collect();
        list.child(
            v_virtual_list(
                cx.entity(),
                "library-preset-rows",
                Rc::new(sizes),
                move |library, visible, _, cx| {
                    visible
                        .filter_map(|position| library.preset_row(position, layout, cx))
                        .collect()
                },
            )
            .track_scroll(&self.presets.scroll),
        )
        .when_some(self.presets.note.clone(), |list, note| {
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
    ) -> Option<impl IntoElement + use<>> {
        let preset = self.presets.at(position)?;
        let id = preset.id;
        let selected = self.presets.cursor == Some(position);
        let renaming = self
            .presets
            .renaming
            .as_ref()
            .filter(|renaming| renaming.id == id);
        let selector = preset_row_selector(id);
        let name = match renaming {
            Some(renaming) => div()
                .capture_action(cx.listener(|library, _: &Escape, window, cx| {
                    library.cancel_rename(window, cx);
                    cx.stop_propagation();
                }))
                .child(Input::new(&renaming.input).aria_label("New name"))
                .into_any_element(),
            None => div()
                .truncate()
                .child(preset.name.clone())
                .into_any_element(),
        };
        let error = renaming.and_then(|renaming| renaming.error.clone());
        Some(
            v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label(preset.name.clone())
                .aria_selected(selected)
                .w_full()
                .h(self.presets.row_height(position))
                .px_2()
                .justify_center()
                .rounded(cx.theme().radius)
                .cursor_pointer()
                .map(|row| theme::focus_ring(row, selected, cx))
                .when(selected, |row| row.bg(cx.theme().accent))
                .hover(|row| row.bg(cx.theme().accent))
                .child(name)
                .when(renaming.is_none(), |row| {
                    row.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(sampling_summary(&preset.params)),
                    )
                })
                .when_some(error, |row, error| {
                    row.child(
                        div()
                            .id("library-preset-rename-error")
                            .debug_selector(|| PRESET_RENAME_ERROR_SELECTOR.to_owned())
                            .role(Role::Alert)
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(error),
                    )
                })
                .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                    library.click_preset(id, event.click_count(), layout, window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                        // The list would otherwise take the focus back from the menu, as it
                        // does on any press inside it.
                        window.prevent_default();
                        cx.stop_propagation();
                        library.show_row_menu(id, event.position, window, cx);
                    }),
                ),
        )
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
