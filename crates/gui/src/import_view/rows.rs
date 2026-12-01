//! How the Import view draws its rows, the line under them and "Import N".

use adamantine_app::import::CollisionChoice;
use gpui::{AnyElement, Context, Div, Pixels, Role, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};

use super::{
    Content, IMPORT_COMMIT_SELECTOR, IMPORT_STATUS_SELECTOR, IMPORT_VIEW_SELECTOR, ImportFile,
    ImportRow, ImportView, RowState, collision_label, collision_select_selector,
    kind_select_selector,
};
use crate::dialog_controls::CONTROL_SIZE;

const ROW_GAP: Pixels = px(12.);
const ROW_PADDING: Pixels = px(8.);
const SELECT_WIDTH: Pixels = px(160.);
const STATE_WIDTH: Pixels = px(200.);

fn state_text(state: &RowState) -> Option<String> {
    match state {
        RowState::Reading => Some("Reading…".to_owned()),
        RowState::Unreadable(reason) | RowState::Failed(reason) => Some(reason.clone()),
        RowState::Ready => None,
        RowState::Skipped => Some("Skipped".to_owned()),
        RowState::Importing => Some("Importing…".to_owned()),
        RowState::Imported => Some("Imported".to_owned()),
    }
}

fn select_box(selector: String, control: impl IntoElement) -> Div {
    div()
        .debug_selector(move || selector)
        .w(SELECT_WIDTH)
        .flex_shrink_0()
        .child(control)
}

impl ImportView {
    /// The kind select of a file that more than one kind reads, while choices can change, and
    /// the kind as text otherwise.
    fn kind_control(
        &self,
        index: usize,
        file: &ImportFile,
        row: &ImportRow,
        first: bool,
    ) -> AnyElement {
        let choosing = self.phase == super::Phase::Choosing;
        match (&file.kind_select, first && choosing) {
            (Some(select), true) => select_box(
                kind_select_selector(index),
                Select::new(select)
                    .placeholder("Choose a kind")
                    .accessibility_label(format!("Kind of {}", row.file))
                    .h(CONTROL_SIZE)
                    .py_0()
                    .text_base(),
            )
            .into_any_element(),
            _ => div()
                .w(SELECT_WIDTH)
                .flex_shrink_0()
                .child(row.kind.map(|kind| kind.to_string()).unwrap_or_default())
                .into_any_element(),
        }
    }

    /// The choice for a taken name while choices can change, and what was chosen otherwise.
    fn collision_control(
        &self,
        index: usize,
        item: usize,
        row: &ImportRow,
        cx: &Context<Self>,
    ) -> AnyElement {
        let item_at = match &self.files[index].content {
            Content::Read(items) => items.get(item),
            Content::Reading | Content::Unreadable(_) => None,
        };
        match (row.collision, item_at, self.phase == super::Phase::Choosing) {
            // The label names the item's own name, the one that is taken, not the name a
            // Rename would store it under.
            (Some(_), Some(item_at), true) => select_box(
                collision_select_selector(index, item),
                Select::new(&item_at.choice_select)
                    .accessibility_label(format!("{} is taken", item_at.name))
                    .h(CONTROL_SIZE)
                    .py_0()
                    .text_base(),
            )
            .into_any_element(),
            (Some(choice), _, _) => div()
                .w(SELECT_WIDTH)
                .flex_shrink_0()
                .when(choice == CollisionChoice::Replace, |label| {
                    label.text_color(cx.theme().danger)
                })
                .child(collision_label(choice))
                .into_any_element(),
            (None, _, _) => div().w(SELECT_WIDTH).flex_shrink_0().into_any_element(),
        }
    }

    fn row(
        &self,
        index: usize,
        item: usize,
        row: &ImportRow,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let failed = matches!(row.state, RowState::Unreadable(_) | RowState::Failed(_));
        let detail: SharedString = if row.preview.is_empty() {
            row.file.clone().into()
        } else {
            format!("{} · {}", row.file, row.preview).into()
        };
        let label: SharedString = format!("{}, {detail}", row.name).into();
        h_flex()
            .id(SharedString::from(format!("import-row-{index}-{item}")))
            .role(Role::Row)
            .aria_label(label)
            .w_full()
            .gap(ROW_GAP)
            .py(ROW_PADDING)
            .border_b_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_medium().truncate().child(row.name.clone()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(detail),
                    ),
            )
            .child(self.kind_control(index, &self.files[index], row, item == 0))
            .child(self.collision_control(index, item, row, cx))
            .child(
                div()
                    .w(STATE_WIDTH)
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(if failed {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .children(state_text(&row.state)),
            )
    }

    fn rows_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows = self.rows();
        let mut shown = rows.iter();
        let mut elements = Vec::new();
        for (index, file) in self.files.iter().enumerate() {
            let count = file.items().len().max(1);
            for item in 0..count {
                if let Some(row) = shown.next() {
                    elements.push(self.row(index, item, row, cx).into_any_element());
                }
            }
        }
        v_flex()
            .id("import-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(elements)
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = self.ready_count();
        h_flex()
            .flex_shrink_0()
            .gap(ROW_GAP)
            .child(
                div()
                    .debug_selector(|| IMPORT_STATUS_SELECTOR.to_owned())
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .children(self.status()),
            )
            .when(self.phase == super::Phase::Choosing, |footer| {
                footer.child(
                    div()
                        .debug_selector(|| IMPORT_COMMIT_SELECTOR.to_owned())
                        .child(
                            Button::new(IMPORT_COMMIT_SELECTOR)
                                .primary()
                                .h(CONTROL_SIZE)
                                .label(format!("Import {count}"))
                                .disabled(!self.can_commit())
                                .on_click(cx.listener(|view, _, _, cx| view.request_commit(cx))),
                        ),
                )
            })
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id(IMPORT_VIEW_SELECTOR)
            .debug_selector(|| IMPORT_VIEW_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label("Import")
            .track_focus(&self.focus)
            .size_full()
            .gap(ROW_GAP)
            .child(self.rows_list(cx))
            .child(self.footer(cx))
    }
}
