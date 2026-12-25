//! The instruct preset editor's form: a name, every sequence and suffix grouped by the turn it
//! wraps, the first and last overrides, the separator and the stop sequences as ordered rows, and
//! the draft they spell. System same as user, in the System group, disables that group's fields
//! while retaining their values.

use adamantine_core::preset::{InstructPreset, StopSequence};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::Kind;
use super::editor::{EditorEvent, LibraryEditor as _, editor_page};
use super::preset_form::{GlobalDraft, PresetEditor, PresetForm, text_input, value_label};
use super::request::Draft;
use crate::dialog_controls::{add_button, field_label, remove_button};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow, RowMoved};

pub const INSTRUCT_EDITOR_SELECTOR: &str = "instruct-editor";
pub const INSTRUCT_STOP_ADD_SELECTOR: &str = "instruct-editor-stop-add";
pub const INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR: &str = "instruct-editor-system-same-as-user";
pub const INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR: &str =
    "instruct-editor-sequences-as-stop-strings";

/// A text field of an instruct preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructField {
    InputSequence,
    InputSuffix,
    OutputSequence,
    OutputSuffix,
    SystemSequence,
    SystemSuffix,
    FirstInputSequence,
    LastInputSequence,
    FirstOutputSequence,
    LastOutputSequence,
    SeparatorSequence,
}

impl InstructField {
    const COUNT: usize = 11;
    pub const ALL: [Self; Self::COUNT] = [
        Self::InputSequence,
        Self::InputSuffix,
        Self::OutputSequence,
        Self::OutputSuffix,
        Self::SystemSequence,
        Self::SystemSuffix,
        Self::FirstInputSequence,
        Self::LastInputSequence,
        Self::FirstOutputSequence,
        Self::LastOutputSequence,
        Self::SeparatorSequence,
    ];

    fn index(self) -> usize {
        self as usize
    }

    /// The field's label inside its group.
    fn label(self) -> &'static str {
        match self {
            Self::InputSequence
            | Self::OutputSequence
            | Self::SystemSequence
            | Self::SeparatorSequence => "Sequence",
            Self::InputSuffix | Self::OutputSuffix | Self::SystemSuffix => "Suffix",
            Self::FirstInputSequence => "First input",
            Self::LastInputSequence => "Last input",
            Self::FirstOutputSequence => "First output",
            Self::LastOutputSequence => "Last output",
        }
    }

    /// The field's name for assistive technology, which hears it outside its group.
    fn accessible_name(self) -> &'static str {
        match self {
            Self::InputSequence => "Input sequence",
            Self::InputSuffix => "Input suffix",
            Self::OutputSequence => "Output sequence",
            Self::OutputSuffix => "Output suffix",
            Self::SystemSequence => "System sequence",
            Self::SystemSuffix => "System suffix",
            Self::FirstInputSequence => "First input sequence",
            Self::LastInputSequence => "Last input sequence",
            Self::FirstOutputSequence => "First output sequence",
            Self::LastOutputSequence => "Last output sequence",
            Self::SeparatorSequence => "Separator sequence",
        }
    }

    fn value(self, preset: &InstructPreset) -> &str {
        match self {
            Self::InputSequence => &preset.input_sequence,
            Self::InputSuffix => &preset.input_suffix,
            Self::OutputSequence => &preset.output_sequence,
            Self::OutputSuffix => &preset.output_suffix,
            Self::SystemSequence => &preset.system_sequence,
            Self::SystemSuffix => &preset.system_suffix,
            Self::FirstInputSequence => &preset.first_input_sequence,
            Self::LastInputSequence => &preset.last_input_sequence,
            Self::FirstOutputSequence => &preset.first_output_sequence,
            Self::LastOutputSequence => &preset.last_output_sequence,
            Self::SeparatorSequence => &preset.separator_sequence,
        }
    }

    fn slot(self, preset: &mut InstructPreset) -> &mut String {
        match self {
            Self::InputSequence => &mut preset.input_sequence,
            Self::InputSuffix => &mut preset.input_suffix,
            Self::OutputSequence => &mut preset.output_sequence,
            Self::OutputSuffix => &mut preset.output_suffix,
            Self::SystemSequence => &mut preset.system_sequence,
            Self::SystemSuffix => &mut preset.system_suffix,
            Self::FirstInputSequence => &mut preset.first_input_sequence,
            Self::LastInputSequence => &mut preset.last_input_sequence,
            Self::FirstOutputSequence => &mut preset.first_output_sequence,
            Self::LastOutputSequence => &mut preset.last_output_sequence,
            Self::SeparatorSequence => &mut preset.separator_sequence,
        }
    }
}

/// Names a field so headless tests can type into it.
pub fn instruct_field_selector(field: InstructField) -> &'static str {
    match field {
        InstructField::InputSequence => "instruct-editor-input-sequence",
        InstructField::InputSuffix => "instruct-editor-input-suffix",
        InstructField::OutputSequence => "instruct-editor-output-sequence",
        InstructField::OutputSuffix => "instruct-editor-output-suffix",
        InstructField::SystemSequence => "instruct-editor-system-sequence",
        InstructField::SystemSuffix => "instruct-editor-system-suffix",
        InstructField::FirstInputSequence => "instruct-editor-first-input-sequence",
        InstructField::LastInputSequence => "instruct-editor-last-input-sequence",
        InstructField::FirstOutputSequence => "instruct-editor-first-output-sequence",
        InstructField::LastOutputSequence => "instruct-editor-last-output-sequence",
        InstructField::SeparatorSequence => "instruct-editor-separator-sequence",
    }
}

/// Names the input of the stop sequence row at `position` so headless tests can type into it.
pub fn instruct_stop_selector(position: usize) -> String {
    format!("instruct-editor-stop-{position}")
}

/// Names the remove button of the stop sequence row at `position`.
pub fn instruct_stop_remove_selector(position: usize) -> String {
    format!("instruct-editor-stop-remove-{position}")
}

/// The groups the form shows the text fields in, each under its heading.
const GROUPS: [(&str, &[InstructField]); 5] = [
    (
        "Input",
        &[InstructField::InputSequence, InstructField::InputSuffix],
    ),
    (
        "Output",
        &[InstructField::OutputSequence, InstructField::OutputSuffix],
    ),
    (
        "System",
        &[InstructField::SystemSequence, InstructField::SystemSuffix],
    ),
    (
        "First and last overrides",
        &[
            InstructField::FirstInputSequence,
            InstructField::LastInputSequence,
            InstructField::FirstOutputSequence,
            InstructField::LastOutputSequence,
        ],
    ),
    ("Separator", &[InstructField::SeparatorSequence]),
];

/// The stop sequences a save stores: the rows in order, without the empty ones, so an empty row
/// left by accident never stops generation at once.
fn stop_sequences(rows: impl IntoIterator<Item = String>) -> StopSequence {
    StopSequence::Multiple(rows.into_iter().filter(|row| !row.is_empty()).collect())
}

/// One stop sequence row, whose focus follows it through moves and whose subscription ends with
/// it.
struct StopRow {
    focus: FocusHandle,
    input: Entity<TextareaState>,
    _changes: Subscription,
}

pub struct InstructEditor {
    form: PresetForm<InstructPreset>,
    fields: [Entity<TextareaState>; InstructField::COUNT],
    stops: Vec<StopRow>,
    stop_list: Entity<OrderedList>,
    stop_scroll: ScrollHandle,
    add_stop_focus: FocusHandle,
    system_same_as_user: bool,
    sequences_as_stop_strings: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for InstructEditor {}

impl InstructEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(
        original: GlobalDraft<InstructPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preset = original.preset.clone();
        let form = PresetForm::new(original, window, cx);
        let mut subscriptions = Vec::new();
        let fields = InstructField::ALL.map(|field| {
            let (input, changes) = text_input(field.value(&preset), window, cx);
            subscriptions.push(changes);
            input
        });
        let stop_list = cx.new(|_| OrderedList::default());
        subscriptions.push(
            cx.subscribe(&stop_list, |editor, _, &RowMoved(from, to), cx| {
                let row = editor.stops.remove(from);
                editor.stops.insert(to, row);
                editor.changed(cx);
            }),
        );
        let mut editor = Self {
            system_same_as_user: preset.system_same_as_user,
            sequences_as_stop_strings: preset.sequences_as_stop_strings,
            form,
            fields,
            stops: Vec::new(),
            stop_list,
            stop_scroll: ScrollHandle::new(),
            add_stop_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        };
        for stop in preset.stop_sequence.as_vec() {
            editor.push_stop(stop, window, cx);
        }
        editor
    }

    fn push_stop(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let (input, changes) = text_input(&value, window, cx);
        self.stops.push(StopRow {
            focus: cx.focus_handle().tab_stop(true),
            _changes: changes,
            input,
        });
    }

    /// What the three kinds of preset editor share: the head of the form and the preview.
    pub fn form(&self) -> &PresetForm<InstructPreset> {
        &self.form
    }

    /// The text `field` holds.
    pub fn value(&self, field: InstructField, cx: &App) -> String {
        self.fields[field.index()].read(cx).value().to_string()
    }

    /// The text of each stop sequence row, in order, empty ones included.
    pub fn stop_rows(&self, cx: &App) -> Vec<String> {
        self.stops
            .iter()
            .map(|row| row.input.read(cx).value().to_string())
            .collect()
    }

    fn add_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_stop(String::new(), window, cx);
        if let Some(row) = self.stops.last() {
            let focus = row.input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Removes the row at `position` and gives the focus to the row now in its place, else to
    /// the one above, else to Add.
    fn remove_stop(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        if position >= self.stops.len() {
            return;
        }
        self.stops.remove(position);
        let next = self
            .stops
            .get(position)
            .or_else(|| self.stops.last())
            .map_or_else(|| self.add_stop_focus.clone(), |row| row.focus.clone());
        window.focus(&next, cx);
        self.changed(cx);
    }

    /// The fields of one group under its `title`, two to a row, and the switch that belongs to it.
    fn group(
        &self,
        title: &'static str,
        fields: &[InstructField],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = fields.chunks(2).map(|row| {
            h_flex()
                .gap_3()
                .items_start()
                .children(row.iter().map(|&field| self.field(field, cx)))
        });
        let system = fields.contains(&InstructField::SystemSequence).then(|| {
            Self::switch(
                INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR,
                "System same as user",
                self.system_same_as_user,
                |editor, on| editor.system_same_as_user = on,
                cx,
            )
        });
        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child(title))
            .children(rows)
            .children(system)
    }

    fn field(&self, field: InstructField, cx: &App) -> impl IntoElement + use<> {
        let selector = instruct_field_selector(field);
        let disabled = self.system_same_as_user
            && matches!(
                field,
                InstructField::SystemSequence | InstructField::SystemSuffix
            );
        let label = field_label(field.label()).when(disabled, |label| {
            label.text_color(cx.theme().muted_foreground)
        });
        let value = self.fields[field.index()].read(cx).value();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(value_label(label, selector, &value, cx))
            .child(
                div().debug_selector(move || selector.to_owned()).child(
                    Textarea::new(&self.fields[field.index()])
                        .disabled(disabled)
                        .font_family(cx.theme().mono_font_family.clone())
                        .aria_label(field.accessible_name()),
                ),
            )
    }

    fn stop_section(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        let rows = self.stops.iter().enumerate().map(|(position, row)| {
            let remove = instruct_stop_remove_selector(position);
            let input = instruct_stop_selector(position);
            let label: SharedString = format!("Stop sequence {}", position + 1).into();
            OrderedRow {
                focus: row.focus.clone(),
                label: label.clone(),
                name: label.clone(),
                selected: false,
                content: h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(move || input)
                            .child(
                                Textarea::new(&row.input)
                                    .font_family(mono.clone())
                                    .aria_label(label),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector({
                                let remove = remove.clone();
                                move || remove
                            })
                            .child(
                                remove_button(
                                    SharedString::from(remove),
                                    format!("Remove stop sequence {}", position + 1),
                                )
                                .on_click(cx.listener(
                                    move |editor, _, window, cx| {
                                        editor.remove_stop(position, window, cx);
                                    },
                                )),
                            ),
                    ),
            }
        });
        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child("Stop sequences"))
            .child(v_flex().flex_shrink_0().child(OrderedList::render(
                &self.stop_list,
                rows,
                Filtering::ShowsAll,
                &self.stop_scroll,
                cx,
            )))
            .child(
                h_flex().child(
                    add_button(INSTRUCT_STOP_ADD_SELECTOR, "Add stop sequence")
                        .track_focus(&self.add_stop_focus)
                        .on_click(cx.listener(|editor, _, window, cx| {
                            editor.add_stop(window, cx);
                        })),
                ),
            )
            .child(Self::switch(
                INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR,
                "Sequences as stop strings",
                self.sequences_as_stop_strings,
                |editor, on| editor.sequences_as_stop_strings = on,
                cx,
            ))
    }

    /// A switch of the preset named `selector`, which `set` stores.
    fn switch(
        selector: &'static str,
        label: &'static str,
        checked: bool,
        set: fn(&mut Self, bool),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        h_flex().child(
            div().debug_selector(move || selector.to_owned()).child(
                Switch::new(selector)
                    .label(label)
                    .checked(checked)
                    .on_click(cx.listener(move |editor, checked: &bool, _, cx| {
                        set(editor, *checked);
                        editor.changed(cx);
                    })),
            ),
        )
    }
}

impl PresetEditor for InstructEditor {
    const KIND: Kind = Kind::InstructPreset;
    type Preset = InstructPreset;
    const DRAFT: fn(GlobalDraft<InstructPreset>) -> Draft = Draft::InstructPreset;

    fn form(&self) -> &PresetForm<InstructPreset> {
        &self.form
    }

    fn form_mut(&mut self) -> &mut PresetForm<InstructPreset> {
        &mut self.form
    }

    fn preset(&self, cx: &App) -> InstructPreset {
        let mut preset = InstructPreset {
            name: self.form.head.name(cx),
            stop_sequence: stop_sequences(self.stop_rows(cx)),
            system_same_as_user: self.system_same_as_user,
            sequences_as_stop_strings: self.sequences_as_stop_strings,
            ..InstructPreset::default()
        };
        for field in InstructField::ALL {
            *field.slot(&mut preset) = self.value(field, cx);
        }
        preset
    }
}

impl Render for InstructEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = v_flex()
            .child(self.form.head.name_field())
            .children(
                GROUPS
                    .iter()
                    .map(|(title, fields)| self.group(title, fields, cx)),
            )
            .child(self.stop_section(cx));
        let body = self.form.page(fields, window, cx);
        editor_page(
            INSTRUCT_EDITOR_SELECTOR,
            &self.form.head,
            body,
            None,
            None,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stop_rows_are_dropped_and_the_rest_keep_their_order_and_commas() {
        let rows = ["</s>", "", "a, b", " "].map(str::to_owned);

        assert_eq!(
            stop_sequences(rows).as_vec(),
            ["</s>", "a, b", " "],
            "a row of a space is a stop sequence, not an empty row"
        );
    }
}
