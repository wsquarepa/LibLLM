//! A group chat's settings: a talkativeness slider for each member, the speaker mode and the
//! optional Scenario.
//!
//! [`GroupSettings`] is a view of its own, which the new-chat wizard embeds on its last step and
//! Edit group… on its Settings tab. The host gives it the cast with `set_members`, or the stored
//! values with `seed`, observes it to follow the Scenario field expanding, and reads the choices
//! when it stores them. Nothing is stored from here.
//!
//! A member's talkativeness is kept as given until the user moves that member's slider: the
//! slider shows it at its nearest notch and the share beside it is worked out from the value
//! itself. So a value off the notches, as `admc` may store or as a change in the number of
//! members leaves one, is never changed by being shown, which in Edit group… would also restart
//! the member's turns.
//!
//! The speaker modes are one radio group and one tab stop, the chosen mode, inside which the
//! arrow keys move the choice and the focus together (ADR-0011).

use std::collections::HashMap;

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    ChatMode, DEFAULT_TALKATIVENESS, notch_to_talkativeness, talkativeness_notches,
    talkativeness_to_notch,
};
use gpui::{
    App, AppContext as _, Axis, Context, Entity, FocusHandle, Pixels, Render, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_base::{Radio, RadioGroup};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use crate::detail_panel::section_label;
use crate::keyboard::{CursorDirection, NextItem, PreviousItem, RADIO_CONTEXT, cursor_step};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
use crate::theme;
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const SCENARIO_SELECTOR: &str = "group-scenario";
pub const SCENARIO_EXPAND_SELECTOR: &str = "group-scenario-expand";
const SCENARIO_SELECTORS: LongTextSelectors =
    LongTextSelectors::new(SCENARIO_SELECTOR, SCENARIO_EXPAND_SELECTOR);
const SCENARIO_LABEL: &str = "Scenario";
const TALKATIVENESS_HEADING: &str = "TALKATIVENESS";
const MODE_HEADING: &str = "SPEAKER MODE";
const MODE_LABEL: &str = "Speaker mode";

/// The speaker modes in the order offered.
const MODES: [ChatMode; 4] = [
    ChatMode::ActionValue,
    ChatMode::WeightedRandom,
    ChatMode::RoundRobin,
    ChatMode::Directed,
];

const COLUMN_GAP: Pixels = px(24.);
const SECTION_GAP: Pixels = px(8.);
const ROW_GAP: Pixels = px(8.);
const NAME_WIDTH: Pixels = px(120.);
const SHARE_WIDTH: Pixels = px(40.);
const DISABLED_OPACITY: f32 = 0.5;
const RADIO_GAP: Pixels = px(12.);
const RADIO_LABEL_GAP: Pixels = px(8.);
const RADIO_SIZE: Pixels = px(16.);
const RADIO_DOT_SIZE: Pixels = px(6.);

/// Names the slider of the member at `position` in the cast so headless tests can click it.
pub fn talkativeness_slider_selector(position: usize) -> String {
    format!("group-talkativeness-{position}")
}

/// Names a speaker mode's radio button so headless tests can click it.
pub fn speaker_mode_selector(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::ActionValue => "group-mode-action-value",
        ChatMode::WeightedRandom => "group-mode-weighted-random",
        ChatMode::RoundRobin => "group-mode-round-robin",
        ChatMode::Directed => "group-mode-directed",
    }
}

pub(crate) fn mode_label(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::ActionValue => "Action value",
        ChatMode::WeightedRandom => "Weighted random",
        ChatMode::RoundRobin => "Round robin",
        ChatMode::Directed => "Directed",
    }
}

/// Each value's share of their total, in whole percent. All zeros when nothing is shared out.
fn share_percentages(values: &[f32]) -> Vec<u32> {
    let total: f32 = values.iter().sum();
    values
        .iter()
        .map(|value| {
            if total > 0. {
                (value / total * 100.).round() as u32
            } else {
                0
            }
        })
        .collect()
}

struct Member {
    id: CharacterId,
    name: SharedString,
    /// The value chosen, which the slider shows at its nearest notch.
    talkativeness: f32,
    slider: Entity<SliderState>,
    _moved: Subscription,
}

pub struct GroupSettings {
    /// In cast order.
    members: Vec<Member>,
    mode: ChatMode,
    /// One per mode of [`MODES`], in order.
    mode_focus: [FocusHandle; MODES.len()],
    scenario: Entity<LongTextField>,
    _resized: Subscription,
}

impl GroupSettings {
    /// No members yet, Action value mode and no scenario.
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scenario = cx
            .new(|cx| LongTextField::new("", SCENARIO_LABEL, SCENARIO_SELECTORS, None, window, cx));
        let resized = cx.subscribe(&scenario, |_, _, event: &LongTextEvent, cx| {
            if *event == LongTextEvent::Resized {
                cx.notify();
            }
        });
        Self {
            members: Vec::new(),
            mode: ChatMode::default(),
            mode_focus: std::array::from_fn(|_| cx.focus_handle()),
            scenario,
            _resized: resized,
        }
    }

    /// Shows the stored settings of a group: each of `members`, in order, with its
    /// talkativeness as stored, `chat_mode` and `scenario`.
    pub(crate) fn seed(
        &mut self,
        members: Vec<(CharacterId, SharedString, f32)>,
        chat_mode: ChatMode,
        scenario: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_members(members, cx);
        self.mode = chat_mode;
        self.scenario
            .update(cx, |field, cx| field.show(scenario, window, cx));
    }

    /// Shows a slider for each of `members`, in order. A member shown before keeps the
    /// talkativeness chosen for it; a new one starts on [`DEFAULT_TALKATIVENESS`].
    pub(crate) fn set_members(
        &mut self,
        members: Vec<(CharacterId, SharedString)>,
        cx: &mut Context<Self>,
    ) {
        let chosen: HashMap<CharacterId, f32> = self
            .members
            .drain(..)
            .map(|member| (member.id, member.talkativeness))
            .collect();
        let members = members
            .into_iter()
            .map(|(id, name)| {
                let talkativeness = chosen.get(&id).copied().unwrap_or(DEFAULT_TALKATIVENESS);
                (id, name, talkativeness)
            })
            .collect();
        self.show_members(members, cx);
    }

    /// Shows a slider for each of `members`, in order, at its talkativeness.
    fn show_members(
        &mut self,
        members: Vec<(CharacterId, SharedString, f32)>,
        cx: &mut Context<Self>,
    ) {
        let notches = talkativeness_notches(members.len());
        self.members = members
            .into_iter()
            .map(|(id, name, talkativeness)| {
                let slider = cx.new(|_| {
                    SliderState::new()
                        .min(0.)
                        .max(f32::from(notches))
                        .step(1.)
                        .default_value(f32::from(talkativeness_to_notch(talkativeness, notches)))
                });
                let member = id.clone();
                let moved = cx.subscribe(&slider, move |form, _, event: &SliderEvent, cx| {
                    if let SliderEvent::Change(value) = event {
                        form.slider_moved(&member, value.end(), cx);
                    }
                });
                Member {
                    id,
                    name,
                    talkativeness,
                    slider,
                    _moved: moved,
                }
            })
            .collect();
        cx.notify();
    }

    fn slider_moved(&mut self, id: &CharacterId, notch: f32, cx: &mut Context<Self>) {
        let notches = talkativeness_notches(self.members.len());
        if let Some(member) = self.members.iter_mut().find(|member| member.id == *id) {
            member.talkativeness = notch_to_talkativeness(notch.round() as u8, notches);
            cx.notify();
        }
    }

    pub fn chat_mode(&self) -> ChatMode {
        self.mode
    }

    /// The percentage share beside each member's slider, in cast order.
    pub fn share_labels(&self) -> Vec<String> {
        let values: Vec<f32> = self
            .members
            .iter()
            .map(|member| member.talkativeness)
            .collect();
        share_percentages(&values)
            .into_iter()
            .map(|percent| format!("{percent}%"))
            .collect()
    }

    /// Each member's talkativeness under its name.
    pub fn talkativeness(&self) -> HashMap<String, f32> {
        self.members
            .iter()
            .map(|member| (member.name.to_string(), member.talkativeness))
            .collect()
    }

    /// The scenario as typed, which may be blank.
    pub fn scenario(&self, cx: &App) -> String {
        self.scenario.read(cx).value(cx)
    }

    /// Whether the Scenario field is expanded, which leaves it the only thing shown.
    pub(crate) fn is_expanded(&self, cx: &App) -> bool {
        self.scenario.read(cx).is_expanded()
    }

    pub(crate) fn scenario_focus(&self, cx: &App) -> FocusHandle {
        self.scenario.read(cx).focus_handle(cx)
    }

    fn set_mode(&mut self, mode: ChatMode, cx: &mut Context<Self>) {
        self.mode = mode;
        cx.notify();
    }

    /// Takes the choice and the focus from the radio button at `from` to the one beside it.
    fn step_mode(
        &mut self,
        from: usize,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(to) = cursor_step(Some(from), MODES.len(), direction) else {
            return;
        };
        let (Some(&mode), Some(focus)) = (MODES.get(to), self.mode_focus.get(to)) else {
            return;
        };
        window.focus(focus, cx);
        self.set_mode(mode, cx);
    }

    fn sliders(&self) -> impl IntoElement + use<> {
        let disabled = !self.mode.uses_talkativeness();
        let rows = self
            .members
            .iter()
            .zip(self.share_labels())
            .enumerate()
            .map(|(position, (member, share))| {
                h_flex()
                    .gap(ROW_GAP)
                    .text_size(SUPPORTING_SIZE)
                    .when(disabled, |row| row.opacity(DISABLED_OPACITY))
                    .child(
                        div()
                            .w(NAME_WIDTH)
                            .flex_shrink_0()
                            .truncate()
                            .child(member.name.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(move || talkativeness_slider_selector(position))
                            .flex_1()
                            .min_w_0()
                            .child(
                                Slider::new(&member.slider)
                                    .disabled(disabled)
                                    .accessibility_label(format!(
                                        "Talkativeness of {}, {share} share",
                                        member.name
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .w(SHARE_WIDTH)
                            .flex_shrink_0()
                            .justify_end()
                            .child(share),
                    )
            });
        v_flex().gap(SECTION_GAP).children(rows)
    }

    fn modes(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let radios = MODES.into_iter().enumerate().map(|(position, mode)| {
            let checked = mode == self.mode;
            let choosing = this.clone();
            Radio::new(mode.as_str())
                .track_focus(&self.mode_focus[position])
                // Only the chosen mode is a tab stop; the arrows reach the others.
                .tab_stop(checked)
                .checked(checked)
                .set_position(position + 1, MODES.len())
                .accessibility_label(mode_label(mode))
                .debug_selector(move || speaker_mode_selector(mode).to_owned())
                .key_context(RADIO_CONTEXT)
                .on_action(cx.listener(move |form, _: &PreviousItem, window, cx| {
                    form.step_mode(position, CursorDirection::Previous, window, cx);
                }))
                .on_action(cx.listener(move |form, _: &NextItem, window, cx| {
                    form.step_mode(position, CursorDirection::Next, window, cx);
                }))
                .on_change(move |_, _, _, cx| {
                    choosing
                        .update(cx, |form, cx| form.set_mode(mode, cx))
                        .ok();
                })
                .flex()
                .items_center()
                .gap(RADIO_LABEL_GAP)
                .rounded(cx.theme().radius)
                .map(|radio| theme::focus_ring(radio, false, cx))
                .focus_visible(|style| theme::focus_ring(style, true, cx))
                .child(radio_indicator(checked, cx))
                .child(mode_label(mode))
        });
        RadioGroup::new("group-speaker-modes")
            .axis(Axis::Horizontal)
            .aria_label(MODE_LABEL)
            .flex()
            .flex_wrap()
            .gap(RADIO_GAP)
            .children(radios)
    }
}

/// The circle of a radio button, filled with a dot when it is chosen.
fn radio_indicator(checked: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(RADIO_SIZE)
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(if checked { theme.primary } else { theme.input })
        .when(checked, |circle| {
            circle.bg(theme.primary).child(
                div()
                    .size(RADIO_DOT_SIZE)
                    .rounded_full()
                    .bg(theme.primary_foreground),
            )
        })
}

impl Render for GroupSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_expanded(cx) {
            return v_flex().flex_1().min_h_0().child(self.scenario.clone());
        }
        let column = || v_flex().flex_1().min_w_0().gap(SECTION_GAP);
        v_flex().flex_shrink_0().child(
            h_flex()
                .items_start()
                .gap(COLUMN_GAP)
                .child(
                    column()
                        .child(section_label(TALKATIVENESS_HEADING, cx))
                        .child(self.sliders()),
                )
                .child(
                    column()
                        .child(section_label(MODE_HEADING, cx))
                        .child(self.modes(cx))
                        .child(self.scenario.clone()),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::share_percentages;

    #[test]
    fn shares_are_of_the_total_and_none_when_every_member_is_muted() {
        assert_eq!(share_percentages(&[1.0, 0.0, 0.5, 0.5]), [50, 0, 25, 25]);
        assert_eq!(share_percentages(&[0.0, 0.0]), [0, 0]);
    }
}
