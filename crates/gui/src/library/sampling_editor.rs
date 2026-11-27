//! The sampling preset editor's form: a name, one slider and number box per parameter, and the
//! draft they spell.

use adamantine_app::sampling_parameters::{Parameter, parameters_changed, read_parameters};
use adamantine_core::sampling::{SamplingParams, SamplingPreset};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Pixels, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use uuid::Uuid;

pub const EDITOR_SELECTOR: &str = "sampling-editor";
pub const EDITOR_NAME_SELECTOR: &str = "sampling-editor-name";
pub const EDITOR_ERROR_SELECTOR: &str = "sampling-editor-error";
pub const EDITOR_RESET_SELECTOR: &str = "sampling-editor-reset";
pub const EDITOR_CANCEL_SELECTOR: &str = "sampling-editor-cancel";
pub const EDITOR_SAVE_SELECTOR: &str = "sampling-editor-save";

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

/// What a save stores. `id` is `None` for a preset that does not exist yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PresetDraft {
    pub(crate) id: Option<Uuid>,
    pub(crate) name: String,
    pub(crate) params: SamplingParams,
}

pub(super) enum EditorEvent {
    Save,
    Cancel,
}

struct ParameterRow {
    parameter: Parameter,
    slider: Entity<SliderState>,
    number: Entity<InputState>,
}

pub struct SamplingEditor {
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: PresetDraft,
    name: Entity<InputState>,
    rows: [ParameterRow; Parameter::COUNT],
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for SamplingEditor {}

impl SamplingEditor {
    /// A form for `preset`, or for a new preset that starts unnamed with the built-in
    /// parameters.
    pub(super) fn new(
        preset: Option<SamplingPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = preset.map_or_else(
            || PresetDraft {
                id: None,
                name: String::new(),
                params: SamplingParams::default(),
            },
            |preset| PresetDraft {
                id: Some(preset.id),
                name: preset.name,
                params: preset.params,
            },
        );
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        name.update(cx, |name, cx| {
            name.set_value(original.name.clone(), window, cx);
        });
        let mut subscriptions =
            vec![
                cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.clear_error(cx);
                    }
                }),
            ];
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
            name,
            rows,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name of the preset being edited, or that it is a new one.
    pub(super) fn title(&self) -> &str {
        match self.original.id {
            Some(_) => &self.original.name,
            None => NEW_PRESET_TITLE,
        }
    }

    /// The text the name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// The text the parameter's number box holds.
    pub fn value(&self, parameter: Parameter, cx: &App) -> String {
        self.row(parameter).number.read(cx).value().to_string()
    }

    /// Why the last save was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn row(&self, parameter: Parameter) -> &ParameterRow {
        &self.rows[parameter.index()]
    }

    fn texts(&self, cx: &App) -> [String; Parameter::COUNT] {
        Parameter::ALL.map(|parameter| self.value(parameter, cx))
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name(cx) != self.original.name
            || parameters_changed(&self.original.params, &self.texts(cx))
    }

    /// What the form spells, or why its numbers cannot be saved.
    pub(super) fn draft(&self, cx: &App) -> Result<PresetDraft, String> {
        let params = read_parameters(&self.original.params, &self.texts(cx))
            .map_err(|error| error.to_string())?;
        Ok(PresetDraft {
            id: self.original.id,
            name: self.name(cx),
            params,
        })
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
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
        self.clear_error(cx);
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
        self.clear_error(cx);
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
        self.clear_error(cx);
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
                    .child(Slider::new(&row.slider).accessibility_label(label)),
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
        let wrapped = |selector: &'static str| div().debug_selector(move || selector.to_owned());
        h_flex()
            .gap_2()
            .justify_between()
            .child(
                wrapped(EDITOR_RESET_SELECTOR).child(
                    Button::new(EDITOR_RESET_SELECTOR)
                        .danger()
                        .label("Reset to defaults")
                        .on_click(cx.listener(|editor, _, window, cx| editor.reset(window, cx))),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        wrapped(EDITOR_CANCEL_SELECTOR).child(
                            Button::new(EDITOR_CANCEL_SELECTOR)
                                .label("Cancel")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel))),
                        ),
                    )
                    .child(
                        wrapped(EDITOR_SAVE_SELECTOR).child(
                            Button::new(EDITOR_SAVE_SELECTOR)
                                .primary()
                                .label("Save")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save))),
                        ),
                    ),
            )
    }
}

impl Render for SamplingEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fields = v_flex()
            .id("sampling-editor-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(
                v_flex().gap_1().child(div().text_sm().child("Name")).child(
                    div()
                        .debug_selector(|| EDITOR_NAME_SELECTOR.to_owned())
                        .child(Input::new(&self.name).aria_label("Name")),
                ),
            )
            .children(self.rows.iter().map(|row| self.parameter_row(row)));
        v_flex()
            .debug_selector(|| EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(fields)
            .when_some(self.error.clone(), |form, error| {
                form.child(
                    div()
                        .id("sampling-editor-error")
                        .debug_selector(|| EDITOR_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(self.footer(cx))
    }
}
