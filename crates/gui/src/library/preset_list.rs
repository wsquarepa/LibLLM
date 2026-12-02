//! The Sampling presets row list: a virtualized list in name order with a filter, a keyboard
//! cursor, inline rename and a context menu per row.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, Pixels, Point, Role, SharedString,
    Stateful, Subscription, Window, div, prelude::*, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use uuid::Uuid;

use super::row_list::{Row, RowList, RowListView, menu_item, row_frame};
use super::{DuplicateItem, Layout, Library, LibraryEvent, NewItem, PresetRequest};
use crate::composer_chips::sampling_summary;
use crate::keyboard::CursorDirection;

pub const PRESET_RENAME_ERROR_SELECTOR: &str = "library-preset-rename-error";
pub(super) const DEFAULT_PRESET_KEPT: &str = "The Default preset cannot be deleted";

/// What the list holds, as its status line names it.
const PRESETS: &str = "sampling presets";
const ROW_HEIGHT: Pixels = px(52.);
/// A row being renamed makes room for why the new name was refused.
const REFUSED_ROW_HEIGHT: Pixels = px(88.);

/// Names a preset's row so headless tests can find it.
pub fn preset_row_selector(id: Uuid) -> String {
    format!("library-sampling-preset-{id}")
}

struct Renaming {
    id: Uuid,
    input: Entity<InputState>,
    error: Option<SharedString>,
    _enter_subscription: Subscription,
}

impl Row for SamplingPreset {
    fn id(&self) -> Uuid {
        self.id
    }

    fn name(&self) -> &str {
        &self.name
    }
}

pub(super) struct PresetList {
    pub(super) rows: RowList<SamplingPreset>,
    renaming: Option<Renaming>,
    /// Why the last action on the selected row did nothing.
    note: Option<SharedString>,
}

impl PresetList {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            rows: RowList::new(cx),
            renaming: None,
            note: None,
        }
    }

    /// Ends whatever was in progress on a row.
    pub(super) fn settle(&mut self, cx: &mut App) {
        self.renaming = None;
        self.rows.close_menu(cx);
        self.note = None;
    }

    /// Puts the cursor on the preset, or on the first row when the filter hides it. Leaving a
    /// row dismisses its note.
    fn select_id(&mut self, id: Uuid) {
        if self.rows.select_id(id) {
            self.note = None;
        }
    }

    fn row_height(&self, position: usize) -> Pixels {
        let refused = self.renaming.as_ref().is_some_and(|renaming| {
            renaming.error.is_some()
                && self
                    .rows
                    .at(position)
                    .is_some_and(|preset| preset.id == renaming.id)
        });
        if refused {
            REFUSED_ROW_HEIGHT
        } else {
            ROW_HEIGHT
        }
    }
}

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
        self.presets.renaming.as_ref()?.error.as_deref()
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
        self.presets.settle(cx);
        self.presets.rows.filter(query);
        cx.notify();
    }

    fn move_preset_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if self.presets.renaming.is_some() {
            cx.propagate();
            return;
        }
        if let Some(moved) = self.presets.rows.step(direction) {
            if moved {
                self.presets.note = None;
            }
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
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return;
        }
        let Some(name) = self.presets.rows.get(id).map(|preset| preset.name.clone()) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        let enter_subscription = cx.subscribe(&input, |library, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                library.commit_rename(cx);
            }
        });
        self.presets.settle(cx);
        self.detail_view = false;
        self.select_preset(id, cx);
        self.presets.renaming = Some(Renaming {
            id,
            input,
            error: None,
            _enter_subscription: enter_subscription,
        });
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = &self.presets.renaming else {
            return;
        };
        let name = renaming.input.read(cx).value().to_string();
        cx.emit(LibraryEvent::SamplingPreset(PresetRequest::Rename {
            id: renaming.id,
            name,
        }));
    }

    /// Ends a rename the application accepted.
    pub(crate) fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.renaming.take().is_some() {
            window.focus(&self.presets.rows.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn fail_rename(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(renaming) = &mut self.presets.renaming {
            renaming.error = Some(message.into());
            cx.notify();
        }
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.renaming.take().is_some() {
            window.focus(&self.presets.rows.focus, cx);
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
            row_height: |library, position| library.presets.row_height(position),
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
        let selected = self.presets.rows.cursor == Some(position);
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
            row_frame(
                selector,
                preset.name.clone(),
                self.presets.row_height(position),
                selected,
                id,
                Self::show_row_menu,
                cx,
            )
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
            })),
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
                } else if library.browsing_regex_rules() {
                    library.new_regex_rule(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, _, cx| {
                let preset = library
                    .selected_preset()
                    .filter(|_| library.browsing_presets());
                let rule = library
                    .selected_regex_rule()
                    .filter(|_| library.browsing_regex_rules());
                match (preset, rule) {
                    (Some(id), _) => library.duplicate_preset(id, cx),
                    (None, Some(id)) => library.duplicate_regex_rule(id, cx),
                    (None, None) => cx.propagate(),
                }
            }))
    }
}
