//! The Sampling presets row list: a virtualized list in name order with a filter, a keyboard
//! cursor, inline rename and a context menu per row.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingPreset};
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Pixels, Point, Role,
    ScrollStrategy, SharedString, Stateful, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, VirtualListScrollHandle};
use uuid::Uuid;

use super::row_list::{RowList, menu_item, row_frame};
use super::{DuplicateItem, Layout, Library, LibraryEvent, NewItem, PresetRequest};
use crate::composer_chips::sampling_summary;
use crate::keyboard::{CursorDirection, cursor_index};
use crate::row_menu::RowMenu;

pub const PRESET_RENAME_ERROR_SELECTOR: &str = "library-preset-rename-error";
pub(super) const DEFAULT_PRESET_KEPT: &str = "The Default preset cannot be deleted";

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

pub(super) struct PresetList {
    /// `None` until the stored presets have been read.
    listed: Option<Result<Vec<SamplingPreset>, String>>,
    /// Positions in the listed presets of those the filter keeps.
    filtered: Vec<usize>,
    /// The selected row's position in `filtered`.
    cursor: Option<usize>,
    query: String,
    pub(super) focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    renaming: Option<Renaming>,
    pub(super) row_menu: Entity<RowMenu>,
    /// The preset the row menu was last opened for.
    menu_row: Option<Uuid>,
    /// Why the last action on the selected row did nothing.
    note: Option<SharedString>,
}

impl PresetList {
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

    fn all(&self) -> &[SamplingPreset] {
        match &self.listed {
            Some(Ok(presets)) => presets,
            _ => &[],
        }
    }

    /// How many presets are stored, once they have been read.
    pub(super) fn count(&self) -> Option<usize> {
        let presets = self.listed.as_ref()?.as_ref().ok()?;
        Some(presets.len())
    }

    /// Where the cursor starts: on the first row the filter keeps.
    fn first(&self) -> Option<usize> {
        (!self.filtered.is_empty()).then_some(0)
    }

    pub(super) fn get(&self, id: Uuid) -> Option<&SamplingPreset> {
        self.all().iter().find(|preset| preset.id == id)
    }

    fn at(&self, position: usize) -> Option<&SamplingPreset> {
        self.all().get(*self.filtered.get(position)?)
    }

    pub(super) fn selected(&self) -> Option<&SamplingPreset> {
        self.at(self.cursor?)
    }

    /// Ends whatever was in progress on a row.
    pub(super) fn settle(&mut self, cx: &mut App) {
        self.renaming = None;
        self.row_menu.update(cx, |menu, cx| menu.close(cx));
        self.note = None;
    }

    fn refilter(&mut self) {
        let query = self.query.to_lowercase();
        self.filtered = self
            .all()
            .iter()
            .enumerate()
            .filter(|(_, preset)| preset.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
    }

    fn position_of(&self, id: Uuid) -> Option<usize> {
        (0..self.filtered.len())
            .find(|position| self.at(*position).is_some_and(|preset| preset.id == id))
    }

    fn select(&mut self, position: Option<usize>) {
        if self.cursor != position {
            self.cursor = position;
            self.note = None;
        }
        if let Some(position) = position {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
    }

    fn row_height(&self, position: usize) -> Pixels {
        let refused = self.renaming.as_ref().is_some_and(|renaming| {
            renaming.error.is_some()
                && self
                    .at(position)
                    .is_some_and(|preset| preset.id == renaming.id)
        });
        if refused {
            REFUSED_ROW_HEIGHT
        } else {
            ROW_HEIGHT
        }
    }

    /// The line the list shows instead of rows.
    fn status(&self) -> Option<SharedString> {
        match &self.listed {
            None => Some("Loading the Library\u{2026}".into()),
            Some(Err(error)) => {
                Some(format!("The sampling presets could not be read: {error}").into())
            }
            Some(Ok(_)) if self.filtered.is_empty() => Some("No matches".into()),
            Some(Ok(_)) => None,
        }
    }
}

impl Library {
    /// The names the Sampling presets list shows, in order.
    pub fn preset_names(&self) -> Vec<String> {
        (0..self.presets.filtered.len())
            .filter_map(|position| self.presets.at(position))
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
        self.presets
            .menu_row
            .filter(|_| self.presets.row_menu.read(cx).is_open())
    }

    /// Shows the stored presets, or why they could not be read, and keeps the selection. If the
    /// selected preset was removed, the cursor stays at its former position, clamped to the list.
    pub(crate) fn show_presets(
        &mut self,
        listed: anyhow::Result<Vec<SamplingPreset>>,
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected_preset();
        let previous_position = self.presets.cursor.unwrap_or(0);
        self.presets.listed = Some(listed.map_err(|error| format!("{error:#}")));
        self.presets.refilter();
        let position = selected.and_then(|id| self.presets.position_of(id));
        self.presets.cursor = position.or_else(|| {
            let last = self.presets.filtered.len().checked_sub(1)?;
            if selected.is_some_and(|id| self.presets.get(id).is_none()) {
                Some(previous_position.min(last))
            } else {
                Some(0)
            }
        });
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
        self.presets.settle(cx);
        self.presets.query = query;
        self.presets.refilter();
        self.presets.cursor = self.presets.first();
        self.presets
            .scroll
            .base_handle()
            .set_offset(gpui::Point::default());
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
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return;
        }
        let Some(name) = self.presets.get(id).map(|preset| preset.name.clone()) else {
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
            window.focus(&self.presets.focus, cx);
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
            window.focus(&self.presets.focus, cx);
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
        self.presets.menu_row = Some(id);
        self.presets
            .row_menu
            .update(cx, |menu, cx| menu.open(position, items, window, cx));
        cx.notify();
    }

    /// Closes the row menu of a preset that is no longer listed, and gives the list the focus
    /// the menu had. Runs on every change of the Library, before the rows are drawn.
    pub(super) fn close_orphaned_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self
            .presets
            .menu_row
            .is_some_and(|id| self.presets.position_of(id).is_some());
        if !listed && self.presets.row_menu.read(cx).is_open() {
            self.presets.row_menu.update(cx, |menu, cx| menu.close(cx));
            window.focus(&self.presets.focus, cx);
        }
    }

    pub(super) fn preset_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let status = self.presets.status();
        let note = if status.is_none() {
            self.presets.note.clone()
        } else {
            None
        };
        RowList {
            id: "library-preset-list",
            rows_id: "library-preset-rows",
            focus: &self.presets.focus,
            scroll: &self.presets.scroll,
            count: self.presets.filtered.len(),
            status,
            row_height: |library, position| library.presets.row_height(position),
            row: Self::preset_row,
            selection: |library| Some((library.presets.cursor?, library.selected_preset()?)),
            move_cursor: Self::move_preset_cursor,
            open: Self::open_preset_row,
            rename: Self::begin_rename,
            delete: |library, id, _, cx| library.delete_preset(id, cx),
            show_menu: Self::show_row_menu,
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
