//! The instruct preset editor's form: a name, every sequence and suffix grouped by the turn it
//! wraps, the first and last overrides, the separator, the stop sequences as ordered rows, and
//! the two switches, and the draft they spell.

use adamantine_app::turn_prompt_preview::PresetDraft;
use adamantine_core::preset::{InstructPreset, StopSequence};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use super::editing::{EditorEvent, FooterSelectors, FormState, editor_error, editor_footer};
use super::global_preset_list::GlobalDraft;
use super::turn_prompt_preview::{TurnPromptPreviewPane, beside_preview, editor_preview};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow, RowMoved};

pub const INSTRUCT_EDITOR_SELECTOR: &str = "instruct-editor";
pub const INSTRUCT_EDITOR_NAME_SELECTOR: &str = "instruct-editor-name";
pub const INSTRUCT_EDITOR_ERROR_SELECTOR: &str = "instruct-editor-error";
pub const INSTRUCT_EDITOR_CANCEL_SELECTOR: &str = "instruct-editor-cancel";
pub const INSTRUCT_EDITOR_SAVE_SELECTOR: &str = "instruct-editor-save";
pub const INSTRUCT_STOP_ADD_SELECTOR: &str = "instruct-editor-stop-add";
pub const INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR: &str = "instruct-editor-system-same-as-user";
pub const INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR: &str =
    "instruct-editor-sequences-as-stop-strings";

const FOOTER_SELECTORS: FooterSelectors = FooterSelectors {
    cancel: INSTRUCT_EDITOR_CANCEL_SELECTOR,
    save: INSTRUCT_EDITOR_SAVE_SELECTOR,
};
const NEW_PRESET_TITLE: &str = "New preset";
const FIELD_LINES: (usize, usize) = (1, 4);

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
            Self::InputSequence | Self::OutputSequence | Self::SystemSequence => "Sequence",
            Self::InputSuffix | Self::OutputSuffix | Self::SystemSuffix => "Suffix",
            Self::FirstInputSequence => "First input",
            Self::LastInputSequence => "Last input",
            Self::FirstOutputSequence => "First output",
            Self::LastOutputSequence => "Last output",
            Self::SeparatorSequence => "Separator",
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
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: GlobalDraft<InstructPreset>,
    name: Entity<InputState>,
    fields: [Entity<TextareaState>; InstructField::COUNT],
    stops: Vec<StopRow>,
    stop_list: Entity<OrderedList>,
    stop_scroll: ScrollHandle,
    add_stop_focus: FocusHandle,
    system_same_as_user: bool,
    sequences_as_stop_strings: bool,
    error: Option<SharedString>,
    preview: Entity<TurnPromptPreviewPane>,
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
        let preset = &original.preset;
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        name.update(cx, |name, cx| {
            name.set_value(preset.name.clone(), window, cx);
        });
        let (preview, relay) =
            editor_preview(PresetDraft::Instruct(Box::new(preset.clone())), window, cx);
        let mut subscriptions = vec![relay, cx.subscribe(&name, Self::changed_on_input)];
        let fields = InstructField::ALL.map(|field| {
            let input = Self::text_input(field.value(preset), window, cx);
            subscriptions.push(cx.subscribe(&input, Self::changed_on_input));
            input
        });
        let stop_list = cx.new(|_| OrderedList::default());
        subscriptions.push(
            cx.subscribe(&stop_list, |editor, _, &RowMoved(from, to), cx| {
                let row = editor.stops.remove(from);
                editor.stops.insert(to, row);
                editor.draft_changed(cx);
                cx.notify();
            }),
        );
        let mut editor = Self {
            system_same_as_user: preset.system_same_as_user,
            sequences_as_stop_strings: preset.sequences_as_stop_strings,
            name,
            fields,
            stops: Vec::new(),
            stop_list,
            stop_scroll: ScrollHandle::new(),
            add_stop_focus: cx.focus_handle().tab_stop(true),
            error: None,
            preview,
            _subscriptions: subscriptions,
            original,
        };
        for stop in editor.original.preset.stop_sequence.as_vec() {
            editor.push_stop(stop, window, cx);
        }
        editor
    }

    fn text_input(
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let (min, max) = FIELD_LINES;
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(min, max));
        input.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx)
        });
        input
    }

    fn changed_on_input<E>(&mut self, _: Entity<E>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            self.draft_changed(cx);
        }
    }

    fn push_stop(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = Self::text_input(&value, window, cx);
        self.stops.push(StopRow {
            focus: cx.focus_handle().tab_stop(true),
            _changes: cx.subscribe(&input, Self::changed_on_input),
            input,
        });
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, or that it is a new preset when it started unnamed.
    pub(super) fn title(&self) -> &str {
        if self.original.preset.name.is_empty() {
            NEW_PRESET_TITLE
        } else {
            &self.original.preset.name
        }
    }

    /// The text the name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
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

    /// Why the last save was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// What the form spells.
    pub(super) fn draft(&self, cx: &App) -> GlobalDraft<InstructPreset> {
        let mut preset = InstructPreset {
            name: self.name(cx),
            stop_sequence: stop_sequences(self.stop_rows(cx)),
            system_same_as_user: self.system_same_as_user,
            sequences_as_stop_strings: self.sequences_as_stop_strings,
            ..InstructPreset::default()
        };
        for field in InstructField::ALL {
            *field.slot(&mut preset) = self.value(field, cx);
        }
        GlobalDraft {
            id: self.original.id,
            preset,
        }
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.draft(cx).preset != self.original.preset
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Clears the refusal of the last save and previews the changed draft.
    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
        let draft = PresetDraft::Instruct(Box::new(self.draft(cx).preset));
        self.preview
            .update(cx, |preview, cx| preview.set_draft(draft, cx));
    }

    /// The turn prompt preview beside the form.
    pub fn preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.preview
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
        self.stop_list.update(cx, |list, cx| list.clear_status(cx));
        self.draft_changed(cx);
        cx.notify();
    }

    fn group(&self, title: &'static str, fields: &[InstructField]) -> impl IntoElement + use<> {
        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child(title))
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .children(fields.iter().map(|&field| self.field(field))),
            )
    }

    fn field(&self, field: InstructField) -> impl IntoElement + use<> {
        let selector = instruct_field_selector(field);
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_xs().child(field.label()))
            .child(div().debug_selector(move || selector.to_owned()).child(
                Textarea::new(&self.fields[field.index()]).aria_label(field.accessible_name()),
            ))
    }

    fn stop_section(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows = self.stops.iter().enumerate().map(|(position, row)| {
            let remove = instruct_stop_remove_selector(position);
            let input = instruct_stop_selector(position);
            let label: SharedString = format!("Stop sequence {}", position + 1).into();
            OrderedRow {
                focus: row.focus.clone(),
                label: label.clone(),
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
                            .child(Textarea::new(&row.input).aria_label(label)),
                    )
                    .child(
                        div()
                            .debug_selector({
                                let remove = remove.clone();
                                move || remove
                            })
                            .child(
                                Button::new(SharedString::from(remove))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .tooltip("Remove")
                                    .on_click(cx.listener(move |editor, _, window, cx| {
                                        editor.remove_stop(position, window, cx);
                                    })),
                            ),
                    ),
            }
        });
        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child("Stop sequences"))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Each row stops generation where it appears. Empty rows are dropped."),
            )
            .child(v_flex().flex_shrink_0().child(OrderedList::render(
                &self.stop_list,
                rows,
                Filtering::ShowsAll,
                &self.stop_scroll,
                cx,
            )))
            .child(
                h_flex().child(
                    div()
                        .debug_selector(|| INSTRUCT_STOP_ADD_SELECTOR.to_owned())
                        .child(
                            Button::new(INSTRUCT_STOP_ADD_SELECTOR)
                                .small()
                                .icon(IconName::Plus)
                                .label("Add stop sequence")
                                .track_focus(&self.add_stop_focus)
                                .on_click(cx.listener(|editor, _, window, cx| {
                                    editor.add_stop(window, cx);
                                })),
                        ),
                ),
            )
    }

    fn switches(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let switch = |selector: &'static str,
                      label: &'static str,
                      checked: bool,
                      set: fn(&mut Self, bool)| {
            div().debug_selector(move || selector.to_owned()).child(
                Switch::new(selector)
                    .label(label)
                    .checked(checked)
                    .on_click(cx.listener(move |editor, checked: &bool, _, cx| {
                        set(editor, *checked);
                        editor.draft_changed(cx);
                        cx.notify();
                    })),
            )
        };
        v_flex()
            .gap_2()
            .child(switch(
                INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR,
                "System same as user",
                self.system_same_as_user,
                |editor, on| editor.system_same_as_user = on,
            ))
            .child(switch(
                INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR,
                "Sequences as stop strings",
                self.sequences_as_stop_strings,
                |editor, on| editor.sequences_as_stop_strings = on,
            ))
    }
}

impl Render for InstructEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = v_flex()
            .id("instruct-editor-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_4()
            .child(
                v_flex().gap_1().child(div().text_sm().child("Name")).child(
                    div()
                        .debug_selector(|| INSTRUCT_EDITOR_NAME_SELECTOR.to_owned())
                        .child(Input::new(&self.name).aria_label("Name")),
                ),
            )
            .children(
                GROUPS
                    .iter()
                    .map(|(title, fields)| self.group(title, fields)),
            )
            .child(self.stop_section(cx))
            .child(self.switches(cx));
        let form = v_flex()
            .size_full()
            .gap_3()
            .child(fields)
            .children(editor_error(
                INSTRUCT_EDITOR_ERROR_SELECTOR,
                self.error.clone(),
                cx,
            ));
        v_flex()
            .debug_selector(|| INSTRUCT_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, &self.preview))
            .child(editor_footer(
                FOOTER_SELECTORS,
                None,
                FormState::Editing,
                cx,
            ))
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
