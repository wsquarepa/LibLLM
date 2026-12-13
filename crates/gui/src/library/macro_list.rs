//! The Macros row list, its selection, and the drafts opened from its actions.

use adamantine_app::macros::copy_name;
use adamantine_core::macros::Macro;
use adamantine_core::macros::{self, MacroError};
use adamantine_core::text::folded_name;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, Pixels, Point, Stateful, Window, div,
    prelude::*, px,
};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, h_flex};

use super::editing::{Arrival, EditorForm, EditorId, open_once_stored};
use super::macro_editor::{MacroDraft, MacroEditor};
use super::row_list::{Row, RowList, RowListView, menu_item, row_frame};
use super::{Kind, Layout, Library, LibraryEvent};
use crate::keyboard::CursorDirection;
use crate::markdown::prepare;

const ROW_HEIGHT: Pixels = px(52.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MacroRequest {
    Save(EditorId, MacroDraft),
    Export(String),
    Delete(String),
}

pub(super) struct ListedMacro {
    pub(super) stored: Macro,
    pub(super) error: Option<MacroError>,
    key: String,
}

impl ListedMacro {
    fn new(stored: Macro) -> Self {
        Self {
            key: folded_name(&stored.name),
            error: macros::validate(&stored.template).err(),
            stored,
        }
    }

    fn first_line(&self) -> &str {
        self.stored.template.lines().next().unwrap_or_default()
    }

    fn label(&self) -> String {
        let mut parts = vec![self.name(), self.first_line()];
        if self.error.is_some() {
            parts.push("Invalid");
        }
        parts.retain(|part| !part.is_empty());
        parts.join(", ")
    }
}

impl Row<String> for ListedMacro {
    fn id(&self) -> String {
        self.key.clone()
    }

    fn name(&self) -> &str {
        &self.stored.name
    }
}

pub(super) struct MacroList {
    pub(super) rows: RowList<ListedMacro, String>,
    pub(super) markdown: Option<Entity<TextViewState>>,
}

impl MacroList {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            rows: RowList::new(cx),
            markdown: None,
        }
    }

    fn render_selected(&mut self, cx: &mut App) {
        self.markdown = self
            .rows
            .selected()
            .map(|row| row.stored.template.as_str())
            .filter(|template| !template.is_empty())
            .map(|template| cx.new(|cx| TextViewState::markdown(&prepare(template).markdown, cx)));
    }
}

impl Library {
    /// The accessible labels of the Macro rows the filter keeps, in name order.
    #[doc(hidden)]
    pub fn macro_row_labels(&self) -> Vec<String> {
        self.macros.rows.shown().map(ListedMacro::label).collect()
    }

    pub(crate) fn browse_macros(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.holds_editor_or_import() {
            self.switch_kind(Kind::Macro, window, cx);
            self.focus_filter(window, cx);
        }
    }

    pub(crate) fn show_macros(
        &mut self,
        listed: anyhow::Result<Vec<Macro>>,
        select: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.macros;
        list.rows.relist(
            listed
                .map(|macros| macros.into_iter().map(ListedMacro::new).collect())
                .map_err(|error| format!("{error:#}")),
        );
        if let Some(name) = select {
            list.rows.select_id(folded_name(name));
        }
        list.render_selected(cx);
        cx.notify();
    }

    pub(super) fn filter_macros(&mut self, query: String, cx: &mut Context<Self>) {
        self.macros.rows.close_menu(cx);
        self.macros.rows.filter(query);
        self.macros.render_selected(cx);
        cx.notify();
    }

    fn move_macro_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if let Some(moved) = self.macros.rows.step(direction) {
            if moved {
                self.macros.render_selected(cx);
            }
            cx.notify();
        }
    }

    fn select_macro(&mut self, key: String, cx: &mut Context<Self>) {
        if self.macros.rows.select_id(key) {
            self.macros.render_selected(cx);
        }
    }

    /// Opens a new Macro draft and returns to where `arrival` came from when it finishes.
    pub(crate) fn new_macro(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        self.switch_kind(Kind::Macro, window, cx);
        let stored = Macro {
            name: String::new(),
            template: String::new(),
        };
        self.open_macro_draft(
            MacroDraft {
                original_name: None,
                stored,
            },
            arrival,
            window,
            cx,
        );
    }

    pub(super) fn edit_macro(&mut self, key: String, _: &mut Window, cx: &mut Context<Self>) {
        open_once_stored(cx, move |library, window, cx| {
            let Some(row) = library.macros.rows.get(key.clone()) else {
                return;
            };
            let stored = row.stored.clone();
            let draft = MacroDraft {
                original_name: Some(stored.name.clone()),
                stored,
            };
            library.open_macro_draft(draft, Arrival::List, window, cx);
        });
    }

    pub(super) fn browsing_macros(&self) -> bool {
        self.kind == Kind::Macro && !self.holds_editor_or_import()
    }

    pub(super) fn duplicate_selected_macro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.macros.rows.selected() {
            self.duplicate_macro(row.id(), window, cx);
        }
    }

    pub(crate) fn return_after_macro_delete(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.macros.rows.shown_count() == 0 {
            self.focus_filter(window, cx);
        } else {
            self.close_detail_view(window, cx);
        }
    }

    pub(super) fn duplicate_macro(&mut self, key: String, _: &mut Window, cx: &mut Context<Self>) {
        open_once_stored(cx, move |library, window, cx| {
            let Some(row) = library.macros.rows.get(key.clone()) else {
                return;
            };
            let name = copy_name(
                &row.stored.name,
                library.macros.rows.all().iter().map(Row::name),
            );
            let stored = Macro {
                name,
                template: row.stored.template.clone(),
            };
            let draft = MacroDraft {
                original_name: None,
                stored,
            };
            library.open_macro_draft(draft, Arrival::List, window, cx);
        });
    }

    fn open_macro_draft(
        &mut self,
        draft: MacroDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        self.macros.rows.close_menu(cx);
        let form = cx.new(|cx| MacroEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::Macro(form),
            arrival,
            None,
            subscription,
            window,
            cx,
        );
    }

    pub(super) fn export_macro(&mut self, key: String, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.macros.rows.get(key) {
            cx.emit(LibraryEvent::Macro(MacroRequest::Export(
                row.stored.name.clone(),
            )));
        }
    }

    pub(super) fn delete_macro(&mut self, key: String, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.macros.rows.get(key) {
            cx.emit(LibraryEvent::Macro(MacroRequest::Delete(
                row.stored.name.clone(),
            )));
        }
    }

    fn open_macro_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.macros.rows.selected() else {
            return;
        };
        if layout == Layout::Narrow {
            self.detail_view = true;
            window.focus(&self.back_focus, cx);
            cx.notify();
        } else {
            self.edit_macro(row.id(), window, cx);
        }
    }

    fn show_macro_menu(
        &mut self,
        key: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.macros.rows.close_menu(cx);
        self.select_macro(key.clone(), cx);
        window.focus(&self.macros.rows.focus, cx);
        let item = menu_item(key.clone(), cx);
        let items = vec![
            item("Edit…", Self::edit_macro),
            item("Duplicate", Self::duplicate_macro),
            item("Export\u{2026}", Self::export_macro),
            item("Delete", Self::delete_macro),
        ];
        self.macros.rows.open_menu(key, position, items, window, cx);
        cx.notify();
    }

    pub(super) fn macro_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        RowListView {
            id: "library-macro-list",
            rows_id: "library-macro-rows",
            list: &self.macros.rows,
            kind: "macros",
            row_height: |_, _| ROW_HEIGHT,
            row: Self::macro_row,
            move_cursor: Self::move_macro_cursor,
            open: Self::open_macro_row,
            rename: Self::edit_macro,
            delete: Self::delete_macro,
            show_menu: Self::show_macro_menu,
            state: |library| &library.macros.rows,
        }
        .render(self, width, layout, cx)
    }

    fn macro_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let row = self.macros.rows.at(position)?;
        let key = row.id();
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        Some(
            row_frame(
                format!("library-macro-row-{}", row.name()),
                row.label(),
                ROW_HEIGHT,
                self.macros.rows.cursor == Some(position),
                key.clone(),
                Self::show_macro_menu,
                cx,
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(row.name().to_owned()),
                    )
                    .when(row.error.is_some(), |line| {
                        line.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(danger)
                                .child("Invalid"),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(row.first_line().to_owned()),
            )
            .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                library.select_macro(key.clone(), cx);
                window.focus(&library.macros.rows.focus, cx);
                if layout == Layout::Narrow || event.click_count() == 2 {
                    library.open_macro_row(layout, window, cx);
                }
                cx.notify();
            })),
        )
    }
}
