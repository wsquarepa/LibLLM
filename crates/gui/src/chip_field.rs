//! A field that adds removable text chips, in a row under it: how a list of short texts, such as
//! an entry's keys, is edited. The host draws the field's visible label. The chip row keeps its
//! height while it is empty, so the first chip moves nothing and the empty row reads as the space
//! before what follows.

use gpui::{
    App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable as _,
    Rems, Role, SharedString, Subscription, Window, div, prelude::*, rems,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use crate::keyboard::{CHIP_CONTEXT, RemoveChip};
use crate::theme;

/// What one row of chips takes: a chip's text and its focus ring.
const CHIP_HEIGHT: Rems = rems(1.75);
const REMOVE: &str = "Remove";

/// Names a chip, or the field that adds one, so that headless tests can find it.
pub(crate) struct ChipSelectors {
    pub(crate) input: &'static str,
    pub(crate) chip: fn(usize) -> String,
}

pub(crate) struct ChipsChanged;

struct Chip {
    text: String,
    focus: FocusHandle,
}

pub(crate) struct ChipField {
    /// What one chip is, as in "Key": a chip announces "Key pier, remove with Delete", and only
    /// "Key pier" while the field is disabled.
    noun: &'static str,
    label: &'static str,
    selectors: ChipSelectors,
    chips: Vec<Chip>,
    input: Entity<InputState>,
    /// Whether the chips are only shown: they take no typing and cannot be removed.
    disabled: bool,
    _subscription: Subscription,
}

impl EventEmitter<ChipsChanged> for ChipField {}

impl ChipField {
    pub(crate) fn new(
        noun: &'static str,
        label: &'static str,
        selectors: ChipSelectors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Add and press Enter"));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |field, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    field.commit_pending(window, cx);
                }
            },
        );
        Self {
            noun,
            label,
            selectors,
            chips: Vec::new(),
            input,
            disabled: false,
            _subscription: subscription,
        }
    }

    /// Keeps the chips as they are, with no typing and no removal, or lets them be edited again.
    pub(crate) fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        cx.notify();
    }

    /// Shows `texts` as the chips, dropping the text waiting to become one. Reports no change.
    pub(crate) fn set_chips(
        &mut self,
        texts: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chips = texts
            .iter()
            .map(|text| Chip {
                text: text.clone(),
                focus: cx.focus_handle(),
            })
            .collect();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    pub(crate) fn texts(&self) -> Vec<String> {
        self.chips.iter().map(|chip| chip.text.clone()).collect()
    }

    /// What each chip announces.
    pub(crate) fn labels(&self) -> Vec<String> {
        self.chips
            .iter()
            .map(|chip| self.chip_label(chip))
            .collect()
    }

    fn chip_label(&self, chip: &Chip) -> String {
        let name = format!("{} {}", self.noun, chip.text);
        if self.disabled {
            name
        } else {
            format!("{name}, remove with Delete")
        }
    }

    /// The text typed and not yet made a chip.
    pub(crate) fn pending(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    pub(crate) fn input_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }

    /// Makes the typed text a chip, if there is any, and reports the change.
    pub(crate) fn commit_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pending(cx);
        if text.is_empty() {
            return;
        }
        self.chips.push(Chip {
            text,
            focus: cx.focus_handle(),
        });
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.emit(ChipsChanged);
        cx.notify();
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled || index >= self.chips.len() {
            return;
        }
        self.chips.remove(index);
        let next = index.min(self.chips.len().saturating_sub(1));
        match self.chips.get(next) {
            Some(chip) => window.focus(&chip.focus, cx),
            None => window.focus(&self.input_focus(cx), cx),
        }
        cx.emit(ChipsChanged);
        cx.notify();
    }

    fn render_chip(&self, index: usize, chip: &Chip, cx: &Context<Self>) -> impl IntoElement {
        let label = self.chip_label(chip);
        let selector = (self.selectors.chip)(index);
        h_flex()
            .id(ElementId::from(("chip", index)))
            .debug_selector(move || selector)
            .key_context(CHIP_CONTEXT)
            .track_focus(&chip.focus.clone().tab_stop(!self.disabled))
            .role(Role::ListItem)
            .aria_label(label)
            .min_h(CHIP_HEIGHT)
            .gap_1()
            .pl_2()
            .items_center()
            .rounded(cx.theme().radius)
            .bg(cx.theme().secondary)
            .text_sm()
            .when(self.disabled, |chip| {
                chip.text_color(cx.theme().muted_foreground)
            })
            .map(|chip| theme::focus_ring(chip, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |field, _: &RemoveChip, window, cx| {
                field.remove(index, window, cx);
            }))
            .child(chip.text.clone())
            .child(
                Button::new(ElementId::from(("remove-chip", index)))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tab_stop(false)
                    .disabled(self.disabled)
                    .tooltip(REMOVE)
                    .accessibility_label(SharedString::from(format!(
                        "Remove {} {}",
                        self.noun.to_lowercase(),
                        chip.text
                    )))
                    .on_click(cx.listener(move |field, _, window, cx| {
                        field.remove(index, window, cx);
                    })),
            )
    }
}

impl Render for ChipField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.selectors.input;
        v_flex()
            .gap_1()
            .child(
                div().debug_selector(move || input.to_owned()).child(
                    Input::new(&self.input)
                        .aria_label(self.label)
                        .disabled(self.disabled),
                ),
            )
            .child(
                h_flex().flex_wrap().gap_1().min_h(CHIP_HEIGHT).children(
                    self.chips
                        .iter()
                        .enumerate()
                        .map(|(index, chip)| self.render_chip(index, chip, cx)),
                ),
            )
    }
}
