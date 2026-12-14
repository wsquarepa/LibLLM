//! How the Import view draws its rows, the line under them and the button beside it.

use gpui::{ClickEvent, Context, Div, Pixels, Role, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};

use super::{
    IMPORT_COMMIT_SELECTOR, IMPORT_STATUS_SELECTOR, IMPORT_VIEW_SELECTOR, ImportRow, ImportView,
    Phase, ROW_DETAILS_SELECTOR, Row, RowState, State, collision_select_selector,
    kind_select_selector, row_selector,
};
use crate::dialog_controls::{CONTROL_SIZE, CutLine};
use crate::settings_modal::choices::Choice;
use crate::theme::type_scale::SUPPORTING_SIZE;

const ROW_GAP: Pixels = px(12.);
const ROW_PADDING: Pixels = px(8.);
const CONTROLS_GAP: Pixels = px(4.);
const SELECT_WIDTH: Pixels = px(160.);
const STATE_WIDTH: Pixels = px(72.);
/// The least a row's text takes beside its controls, which go under it where this does not fit.
const TEXT_MIN_WIDTH: Pixels = px(240.);
/// Wide enough for "Import 99", so that the button keeps its place as Done.
const BUTTON_MIN_WIDTH: Pixels = px(96.);

/// The word beside a row's name. Why a row cannot be stored is told under the name.
fn state_word(state: &RowState) -> Option<&'static str> {
    match state {
        RowState::Ready | RowState::Unreadable(_) => None,
        RowState::Reading => Some("Reading…"),
        RowState::Skipped => Some("Skipped"),
        RowState::Importing => Some("Importing…"),
        RowState::Imported => Some("Imported"),
        RowState::Failed(_) => Some("Failed"),
    }
}

/// The place of a row's control, the same size whether it holds a select, words or nothing.
fn control_cell() -> Div {
    h_flex().w(SELECT_WIDTH).h(CONTROL_SIZE).flex_shrink_0()
}

fn select_box<V: Clone + PartialEq + 'static>(
    selector: String,
    select: Select<Vec<Choice<V>>>,
) -> Div {
    control_cell()
        .debug_selector(move || selector)
        .child(select.h(CONTROL_SIZE).py_0().text_base())
}

impl ImportView {
    /// The kind select of a file that more than one kind reads, or the kind as text. Choices can
    /// change until the commit begins.
    fn kind_control(&self, row: &Row, shown: &ImportRow) -> Div {
        match &self.files[row.id.file].kind_select {
            Some(select) if row.id.item == 0 => select_box(
                kind_select_selector(row.id.file),
                Select::new(select)
                    .placeholder("Choose a kind")
                    .accessibility_label(format!("Kind of {}", shown.file))
                    .disabled(self.phase != Phase::Choosing),
            ),
            _ => control_cell().children(row.kind.map(|kind| kind.to_string())),
        }
    }

    /// The choice for a taken name.
    fn collision_control(&self, row: &Row, shown: &ImportRow) -> Div {
        match &row.state {
            // The label names the item's own name, the one that is taken, not the name a
            // Rename would store it under.
            State::Item(pending) if shown.collision.is_some() => select_box(
                collision_select_selector(row.id.file, row.id.item),
                Select::new(&pending.choice_select)
                    .accessibility_label(format!("{} is taken", row.name))
                    .disabled(self.phase != Phase::Choosing),
            ),
            _ => control_cell(),
        }
    }

    /// A row: its name with how it stands, what it is from and holds, or why it failed, and its
    /// controls. Each part has its place in every state, so a row never moves another.
    fn row(&self, row: &Row, cx: &Context<Self>) -> impl IntoElement + use<> {
        let shown = self.shown(row);
        let (index, item) = (row.id.file, row.id.item);
        let theme = cx.theme();
        let (said, failed) = match &shown.state {
            RowState::Unreadable(reason) | RowState::Failed(reason) => (reason, true),
            _ => (&shown.preview, false),
        };
        // A file that was not read is named by its own row.
        let detail: SharedString = match (shown.file == shown.name, said.as_str()) {
            (true, said) => said.to_owned(),
            (false, "") => shown.file.clone(),
            (false, said) => format!("{} · {said}", shown.file),
        }
        .into();
        let label: SharedString = format!("{}, {detail}", shown.name).into();
        let line = CutLine {
            failed,
            selector: "import-row-line",
            details_selector: ROW_DETAILS_SELECTOR,
            title: if failed { "Not imported" } else { "Preview" },
            reason: detail.clone(),
            report: detail,
        };
        h_flex()
            .id(SharedString::from(row_selector(index, item)))
            .debug_selector(move || row_selector(index, item))
            .role(Role::Row)
            .aria_label(label)
            .w_full()
            .flex_wrap()
            .gap_x(ROW_GAP)
            .gap_y(CONTROLS_GAP)
            .py(ROW_PADDING)
            .border_b_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(TEXT_MIN_WIDTH)
                    .child(
                        h_flex()
                            .gap(ROW_GAP)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_medium()
                                    .truncate()
                                    .child(shown.name.clone()),
                            )
                            .child(
                                div()
                                    .w(STATE_WIDTH)
                                    .flex_shrink_0()
                                    .text_size(SUPPORTING_SIZE)
                                    .text_right()
                                    .text_color(if failed {
                                        theme.danger
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .children(state_word(&shown.state)),
                            ),
                    )
                    .child(h_flex().h(CONTROL_SIZE).items_start().child(line)),
            )
            .child(
                h_flex()
                    .gap(ROW_GAP)
                    .child(self.kind_control(row, &shown))
                    .child(self.collision_control(row, &shown)),
            )
    }

    fn rows_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let elements: Vec<_> = self
            .rows
            .iter()
            .map(|row| self.row(row, cx).into_any_element())
            .collect();
        v_flex()
            .id("import-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(elements)
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (label, pressable) = match self.phase {
            Phase::Choosing | Phase::Committing => {
                (format!("Import {}", self.ready_count()), self.can_commit())
            }
            Phase::Finished => ("Done".to_owned(), true),
        };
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
            .child(
                div()
                    .debug_selector(|| IMPORT_COMMIT_SELECTOR.to_owned())
                    .child(
                        Button::new(IMPORT_COMMIT_SELECTOR)
                            .track_focus(&self.button_focus)
                            .primary()
                            .h(CONTROL_SIZE)
                            .min_w(BUTTON_MIN_WIDTH)
                            .label(label)
                            .disabled(!pressable)
                            // The second click of a double click on "Import N" can land on Done.
                            .on_click(cx.listener(|view, click: &ClickEvent, window, cx| {
                                if click.click_count() <= 1 {
                                    view.press_button(window, cx);
                                }
                            })),
                    ),
            )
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
