//! The sampling preset editor's form: a name, one slider and number box per parameter, and the
//! draft they spell.

use adamantine_app::sampling_parameters::{
    Parameter, ParameterError, parameters_changed, read_parameters,
};
use adamantine_core::sampling::{SamplingParams, SamplingPreset};
use adamantine_core::text::error_chain;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Pixels, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{h_flex, v_flex};
use uuid::Uuid;

use super::editor::{DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_footer};
use super::{Draft, Kind, LibraryEvent, LibraryRequest};
use crate::dialog_controls::pointer_slider;

pub const EDITOR_SELECTOR: &str = "sampling-editor";
pub const EDITOR_RESET_SELECTOR: &str = "sampling-editor-reset";

const NEW_PRESET_TITLE: &str = "New preset";
const LABEL_WIDTH: Pixels = px(200.);
const NUMBER_WIDTH: Pixels = px(96.);

/// Names a parameter's number box so headless tests can type into it.
pub fn parameter_selector(parameter: Parameter) -> &'static str {
    match parameter {
        Parameter::Temperature => "sampling-editor-temperature",
        Parameter::TopP => "sampling-editor-top-p",
        Parameter::TopK => "sampling-editor-top-k",
        Parameter::MinP => "sampling-editor-min-p",
        Parameter::RepeatPenalty => "sampling-editor-repeat-penalty",
        Parameter::RepeatLastN => "sampling-editor-repeat-last-n",
        Parameter::MaxTokens => "sampling-editor-max-tokens",
    }
}

/// Names a parameter's slider so headless tests can click it.
pub fn slider_selector(parameter: Parameter) -> String {
    format!("{}-slider", parameter_selector(parameter))
}

/// What a save stores. `id` is `None` for a preset that does not exist yet. The default is an
/// unnamed new preset with the built-in parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PresetDraft {
    pub(crate) id: Option<Uuid>,
    pub(crate) name: String,
    pub(crate) params: SamplingParams,
}

impl From<SamplingPreset> for PresetDraft {
    fn from(preset: SamplingPreset) -> Self {
        Self {
            id: Some(preset.id),
            name: preset.name,
            params: preset.params,
        }
    }
}

struct ParameterRow {
    parameter: Parameter,
    slider: Entity<SliderState>,
    number: Entity<InputState>,
}

pub struct SamplingEditor {
    /// The draft as it started or was last stored, which the form is compared with to tell whether
    /// it changed.
    original: PresetDraft,
    head: DraftHead,
    rows: [ParameterRow; Parameter::COUNT],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for SamplingEditor {}

impl SamplingEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(original: PresetDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let head = DraftHead::new(&original.name, NEW_PRESET_TITLE, "Preset name", window, cx);
        let mut subscriptions = Vec::new();
        let rows = Parameter::ALL.map(|parameter| {
            let range = parameter.slider();
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(range.min)
                    .max(range.max)
                    .step(range.step)
                    .default_value(parameter.slider_position(&original.params))
            });
            let number = cx.new(|cx| InputState::new(window, cx));
            number.update(cx, |number, cx| {
                number.set_value(parameter.shown(&original.params), window, cx);
            });
            subscriptions.push(cx.subscribe_in(
                &slider,
                window,
                move |editor, _, event: &SliderEvent, window, cx| {
                    if let SliderEvent::Change(value) = event {
                        editor.slider_moved(parameter, value.end(), window, cx);
                    }
                },
            ));
            subscriptions.push(cx.subscribe_in(
                &number,
                window,
                move |editor, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.number_typed(parameter, window, cx);
                    }
                },
            ));
            ParameterRow {
                parameter,
                slider,
                number,
            }
        });
        Self {
            original,
            head,
            rows,
            _subscriptions: subscriptions,
        }
    }

    /// The text the parameter's number box holds.
    pub fn value(&self, parameter: Parameter, cx: &App) -> String {
        self.row(parameter).number.read(cx).value().to_string()
    }

    fn row(&self, parameter: Parameter) -> &ParameterRow {
        &self.rows[parameter.index()]
    }

    fn texts(&self, cx: &App) -> [String; Parameter::COUNT] {
        Parameter::ALL.map(|parameter| self.value(parameter, cx))
    }

    /// What the form spells, or why its numbers cannot be saved.
    fn draft(&self, cx: &App) -> Result<PresetDraft, ParameterError> {
        let params = read_parameters(&self.original.params, &self.texts(cx))?;
        Ok(PresetDraft {
            id: self.original.id,
            name: self.head.name(cx),
            params,
        })
    }

    fn slider_moved(
        &mut self,
        parameter: Parameter,
        position: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = parameter.slider_text(position);
        self.row(parameter)
            .number
            .update(cx, |number, cx| number.set_value(text, window, cx));
        self.head.clear();
        cx.notify();
    }

    /// Moves the slider to a typed number. Text that is not a number leaves it where it is.
    fn number_typed(&mut self, parameter: Parameter, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(position) = self.value(parameter, cx).trim().parse::<f32>()
            && position.is_finite()
        {
            self.row(parameter)
                .slider
                .update(cx, |slider, cx| slider.set_value(position, window, cx));
        }
        self.head.clear();
        cx.notify();
    }

    /// Puts the built-in parameters in the form and leaves the name.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = SamplingParams::default();
        for row in &self.rows {
            let parameter = row.parameter;
            row.number.update(cx, |number, cx| {
                number.set_value(parameter.shown(&defaults), window, cx);
            });
            row.slider.update(cx, |slider, cx| {
                slider.set_value(parameter.slider_position(&defaults), window, cx);
            });
        }
        self.head.clear();
        cx.notify();
    }

    fn parameter_row(&self, row: &ParameterRow) -> impl IntoElement {
        let label = row.parameter.label();
        let number = parameter_selector(row.parameter);
        let slider = slider_selector(row.parameter);
        h_flex()
            .gap_3()
            .child(div().w(LABEL_WIDTH).flex_shrink_0().text_sm().child(label))
            .child(
                div()
                    .debug_selector(move || slider)
                    .flex_1()
                    .min_w_0()
                    .child(pointer_slider(
                        Slider::new(&row.slider).accessibility_label(label),
                    )),
            )
            .child(
                div()
                    .debug_selector(move || number.to_owned())
                    .w(NUMBER_WIDTH)
                    .flex_shrink_0()
                    .child(Input::new(&row.number).aria_label(label)),
            )
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let reset = div()
            .debug_selector(|| EDITOR_RESET_SELECTOR.to_owned())
            .child(
                Button::new(EDITOR_RESET_SELECTOR)
                    .danger()
                    .label("Reset to defaults")
                    .on_click(cx.listener(|editor, _, window, cx| editor.reset(window, cx))),
            )
            .into_any_element();
        editor_footer(Some(reset), cx)
    }
}

impl LibraryEditor for SamplingEditor {
    const KIND: Kind = Kind::SamplingPreset;

    type Stored = PresetDraft;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.head.name(cx) != self.original.name
            || parameters_changed(&self.original.params, &self.texts(cx))
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        self.draft(cx)
            .map(|draft| LibraryRequest::save(editor, Draft::SamplingPreset(draft)).into())
            .map_err(|error| Refusal::Form(error_chain(&error)))
    }

    fn continue_on(&mut self, stored: PresetDraft) {
        self.head.stored_as(&stored.name);
        self.original = stored;
    }
}

impl Render for SamplingEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = v_flex()
            .id("sampling-editor-fields")
            .flex_1()
            .min_h_0()
            .track_scroll(self.head.page())
            .overflow_y_scroll()
            .gap_3()
            .child(self.head.name_field(div().text_sm(), cx))
            .children(self.rows.iter().map(|row| self.parameter_row(row)));
        v_flex()
            .debug_selector(|| EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(fields)
            .children(self.head.error_line(cx))
            .child(self.footer(cx))
    }
}
