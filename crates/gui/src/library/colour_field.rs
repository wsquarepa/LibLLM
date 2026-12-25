//! One colour of the theme editor: a text input holding the colour exactly as typed, beside a
//! swatch that opens the toolkit's colour picker. An empty input means the colour is derived: its
//! placeholder shows the colour the window resolves for it, and the swatch's name says "derived".
//! The input is checked against the toolkit's grammar for its key as the installer checks a
//! theme file, and says why it cannot be read once the user leaves it.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, Hsla, Pixels,
    SharedString, Subscription, Window, div, prelude::*, px, relative,
};
use gpui_component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Colorize as _, Theme, ThemeColor, h_flex, v_flex};

use crate::dialog_controls::field_label;
use crate::feedback_line::{Tone, feedback_line};
use crate::theme::check_colour;

const LABEL_WIDTH: Pixels = px(200.);
const DERIVED: &str = "derived";
/// The share of the text colour in a swatch's edge, which then stands apart from the page even
/// where the swatch has its colour. The picker's own edge is its fill, darkened.
const SWATCH_EDGE_OPACITY: f32 = 0.3;

/// Names a colour's input so headless tests can type into it.
pub fn colour_field_selector(key: &str) -> String {
    format!("theme-colour-{key}")
}

/// Names the line saying why a colour's input cannot be read.
pub fn colour_error_selector(key: &str) -> String {
    format!("theme-colour-{key}-error")
}

fn colour_swatch_selector(key: &str) -> String {
    format!("theme-colour-{key}-swatch")
}

/// A toolkit colour the editor offers: the key a theme file sets it under, the label the form
/// shows, and where the resolved colour is in the active theme.
pub(super) struct ColourKey {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) resolved: fn(&ThemeColor) -> Hsla,
}

pub(super) enum ColourFieldEvent {
    Changed,
    Blurred,
}

pub(super) struct ColourField {
    colour: ColourKey,
    input: Entity<InputState>,
    picker: Entity<ColorPickerState>,
    /// Why the input cannot be read, shown once the user left it.
    error: Option<SharedString>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<ColourFieldEvent> for ColourField {}

impl ColourField {
    /// A field for `colour` holding `value`, empty for a derived colour.
    pub(super) fn new(
        colour: ColourKey,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let resolved = (colour.resolved)(&cx.theme().colors);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(resolved.to_hex()));
        input.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx)
        });
        let picker = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(plain_colour(value).unwrap_or(resolved))
        });
        let typed = cx.subscribe_in(
            &input,
            window,
            |field, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => field.typed(window, cx),
                InputEvent::Blur => {
                    field.check(cx);
                    cx.emit(ColourFieldEvent::Blurred);
                }
                InputEvent::PressEnter { .. } | InputEvent::Focus => {}
            },
        );
        let picked = cx.subscribe_in(
            &picker,
            window,
            |field, _, event: &ColorPickerEvent, window, cx| {
                let ColorPickerEvent::Change(Some(colour)) = event else {
                    return;
                };
                let hex = colour.to_hex();
                field
                    .input
                    .update(cx, |input, cx| input.set_value(hex, window, cx));
                field.typed(window, cx);
            },
        );
        let themed = cx.observe_global_in::<Theme>(window, |field, window, cx| {
            field.follow_theme(window, cx);
        });
        Self {
            colour,
            input,
            picker,
            error: None,
            _subscriptions: [typed, picked, themed],
        }
    }

    pub(super) fn key(&self) -> &'static str {
        self.colour.key
    }

    pub(super) fn label(&self) -> &'static str {
        self.colour.label
    }

    /// The colour as typed, empty when it is derived.
    pub(super) fn value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Clears the input for a batch reset. The editor previews once after all fields clear.
    pub(super) fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).value().is_empty() {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.error = None;
        self.show_in_picker(window, cx);
        cx.notify();
    }

    pub(super) fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Whether the toolkit reads what the input holds. An empty input is a derived colour.
    pub(super) fn is_valid(&self, cx: &App) -> bool {
        let value = self.value(cx);
        value.is_empty() || check_colour(self.colour.key, &value).is_ok()
    }

    /// Shows why the input cannot be read, or withdraws the reason once it can. Returns whether
    /// it can.
    pub(super) fn check(&mut self, cx: &mut Context<Self>) -> bool {
        let value = self.value(cx);
        let error = if value.is_empty() {
            None
        } else {
            check_colour(self.colour.key, &value)
                .err()
                .map(|_| SharedString::from(format!("{value:?} is not a colour")))
        };
        let valid = error.is_none();
        if self.error != error {
            self.error = error;
            cx.notify();
        }
        valid
    }

    /// Follows a change to the input: the picker takes the colour typed, or the resolved one
    /// while it is derived, and a reason shown is withdrawn once the input can be read.
    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.error.is_some() {
            self.check(cx);
        }
        self.show_in_picker(window, cx);
        cx.emit(ColourFieldEvent::Changed);
        cx.notify();
    }

    /// Shows what the window now resolves for the colour as the placeholder, and in the picker
    /// while the colour is derived.
    fn follow_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let resolved = self.resolved(cx).to_hex();
        self.input
            .update(cx, |input, cx| input.set_placeholder(resolved, window, cx));
        self.show_in_picker(window, cx);
    }

    /// Puts the colour the field stands for in the picker, unless the picker is open, where the
    /// user is choosing one.
    fn show_in_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.read(cx).is_open() {
            return;
        }
        let shown = plain_colour(&self.value(cx)).unwrap_or_else(|| self.resolved(cx));
        self.picker.update(cx, |picker, cx| {
            if picker.value() != Some(shown) {
                picker.set_value(shown, window, cx);
            }
        });
    }

    fn resolved(&self, cx: &App) -> Hsla {
        (self.colour.resolved)(&cx.theme().colors)
    }
}

/// How far inside the input's box its error is drawn, clear of the border.
const ERROR_INSET: Pixels = px(2.);
/// Where along the input its error starts.
const ERROR_START: f32 = 0.3;

/// The colour `value` names when the plain colour grammar reads it. A gradient, which a
/// background key also takes, has no one colour for the picker.
fn plain_colour(value: &str) -> Option<Hsla> {
    gpui_component::try_parse_color(value).ok()
}

impl Render for ColourField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.colour.key;
        let label = self.colour.label;
        let value = self.value(cx);
        let shown = if value.is_empty() {
            format!("{DERIVED}, {}", self.resolved(cx).to_hex())
        } else {
            value
        };
        let swatch = colour_swatch_selector(key);
        let input = colour_field_selector(key);
        let error = colour_error_selector(key);
        v_flex().gap_1().child(
            h_flex()
                .gap_3()
                .child(field_label(label).w(LABEL_WIDTH).flex_shrink_0())
                .child(
                    div()
                        .debug_selector(move || swatch)
                        .relative()
                        .child(
                            ColorPicker::new(&self.picker)
                                .accessibility_label(format!("{label} colour: {shown}")),
                        )
                        // Over the picker's own edge; with no listener it lets the press through.
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().foreground.opacity(SWATCH_EDGE_OPACITY)),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .debug_selector(move || input)
                                .child(Input::new(&self.input).aria_label(label)),
                        )
                        // Over the end of the input, which a colour is too short to reach.
                        .children(self.error.clone().map(|message| {
                            h_flex()
                                .absolute()
                                .top(ERROR_INSET)
                                .bottom(ERROR_INSET)
                                .left(relative(ERROR_START))
                                .right(ERROR_INSET)
                                .bg(cx.theme().background)
                                .child(feedback_line(error, label, message, Tone::Failed))
                        })),
                ),
        )
    }
}
