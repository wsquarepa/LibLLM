//! How the Import view draws its rows, the line under them and the button beside it.

use gpui::{ClickEvent, Context, Div, Pixels, Role, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::select::Select;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};

use super::{
    IMPORT_COMMIT_SELECTOR, IMPORT_STATUS_SELECTOR, IMPORT_VIEW_SELECTOR, ImportRow, ImportView,
    Phase, ROW_LINE_SELECTOR, Row, RowState, State, collision_select_selector,
    kind_select_selector, row_selector,
};
use crate::dialog_controls::{CONTROL_SIZE, footer_bar, page};
use crate::feedback_line::{Tone, cut_line, summed_up_line};
use crate::settings_modal::choices::Choice;
use crate::theme::type_scale::SUPPORTING_SIZE;

const PADDING: Pixels = px(16.);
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
        RowState::Ready | RowState::Skipped | RowState::Unreadable(_) => None,
        RowState::Reading => Some("Reading…"),
        RowState::Importing => Some("Importing…"),
        RowState::Imported => Some("Imported"),
        RowState::Failed(_) => Some("Failed"),
    }
}

/// The line under a row's name: what the row holds, or why it cannot be stored, after the file it
/// is from. `taken` is the item's own name when a stored one has it, told first so that it is not
/// the part that gets cut.
fn row_detail(file: &str, name: &str, said: &str, taken: Option<&str>) -> String {
    // A file that was not read is named by its own row.
    let held = match (file == name, said) {
        (true, said) => said.to_owned(),
        (false, "") => file.to_owned(),
        (false, said) => format!("{file}: {said}"),
    };
    match taken {
        Some(taken) => format!("{taken} is taken. {held}"),
        None => held,
    }
}

/// The label of the button that stores `ready` rows.
fn commit_label(ready: usize) -> String {
    match ready {
        0 => "Import".to_owned(),
        ready => format!("Import {ready}"),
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
        let damaged = matches!(&row.state, State::Unreadable(unreadable) if unreadable.damaged);
        match &self.files[row.id.file].kind_select {
            Some(select) if row.id.item == 0 && !damaged => select_box(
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
        // The collision select shows without a word of why; a failure says more than it does.
        let taken = (!failed && shown.collision.is_some()).then_some(row.name.as_str());
        let detail: SharedString = row_detail(&shown.file, &shown.name, said, taken).into();
        let label: SharedString = format!("{}, {detail}", shown.name).into();
        let (title, tone) = if failed {
            ("Not imported", Tone::Failed)
        } else {
            ("Preview", Tone::Quiet)
        };
        let report = match &row.state {
            State::Unreadable(unreadable) if unreadable.report != unreadable.said => {
                unreadable.report.clone().into()
            }
            _ => detail.clone(),
        };
        let line = summed_up_line(ROW_LINE_SELECTOR, title, detail, report, tone).two_lines();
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
        page(
            "import-rows",
            &self.scroll,
            v_flex().px(PADDING).children(elements),
        )
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (label, pressable) = match self.phase {
            Phase::Choosing | Phase::Committing => {
                (commit_label(self.ready_count()), self.can_commit())
            }
            Phase::Finished => ("Done".to_owned(), true),
        };
        let tone = match self.phase {
            Phase::Finished if self.full_backup_lost() => Tone::Warning,
            _ => Tone::Quiet,
        };
        let status = self
            .status()
            .map(|status| cut_line(IMPORT_STATUS_SELECTOR, "Import", status.into(), tone));
        let commit = Button::new(IMPORT_COMMIT_SELECTOR)
            .debug_selector(|| IMPORT_COMMIT_SELECTOR.to_owned())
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
            }));
        footer_bar(None, status, [commit], cx)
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
            .child(self.rows_list(cx))
            .child(self.footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{commit_label, row_detail};

    #[test]
    fn a_taken_name_leads_the_line_under_the_row() {
        assert_eq!(
            row_detail("a.json", "Ada (2)", "1 greeting", Some("Ada")),
            "Ada is taken. a.json: 1 greeting"
        );
        assert_eq!(
            row_detail("a.json", "Ada", "1 greeting", None),
            "a.json: 1 greeting"
        );
        assert_eq!(row_detail("a.json", "Ada", "", None), "a.json");
        assert_eq!(row_detail("a.json", "a.json", "Not JSON", None), "Not JSON");
    }

    #[test]
    fn the_import_button_offers_no_count_of_nothing() {
        assert_eq!(commit_label(0), "Import");
        assert_eq!(commit_label(2), "Import 2");
    }
}
