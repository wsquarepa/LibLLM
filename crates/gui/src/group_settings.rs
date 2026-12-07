//! A group chat's settings: a talkativeness slider for each member, the speaker mode and the
//! optional Scenario.
//!
//! [`GroupSettings`] is a view of its own, which the new-chat wizard embeds on its last step. The
//! host gives it the cast with `set_members`, observes it to follow the Scenario field expanding,
//! and reads the choices when it stores them. Nothing is stored from here.

use std::collections::HashMap;

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    ChatMode, DEFAULT_TALKATIVENESS, notch_to_talkativeness, talkativeness_notches,
    talkativeness_to_notch,
};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Pixels, Render, Role, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{h_flex, v_flex};

use crate::detail_panel::section_label;
use crate::keyboard::{CursorDirection, NextItem, PreviousItem, RADIO_CONTEXT, cursor_step};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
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

fn mode_label(mode: ChatMode) -> &'static str {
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
            scenario,
            _resized: resized,
        }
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
        let notches = talkativeness_notches(members.len());
        self.members = members
            .into_iter()
            .map(|(id, name)| {
                let talkativeness = chosen.get(&id).copied().unwrap_or(DEFAULT_TALKATIVENESS);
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
    pub(crate) fn talkativeness(&self) -> HashMap<String, f32> {
        self.members
            .iter()
            .map(|member| (member.name.to_string(), member.talkativeness))
            .collect()
    }

    /// The scenario as typed, which may be blank.
    pub(crate) fn scenario(&self, cx: &App) -> String {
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
        let Some(&mode) =
            cursor_step(Some(from), MODES.len(), direction).and_then(|to| MODES.get(to))
        else {
            return;
        };
        self.set_mode(mode, cx);
        // The radio buttons are neighbours in the tab order.
        match direction {
            CursorDirection::Previous => window.focus_prev(cx),
            CursorDirection::Next => window.focus_next(cx),
        }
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
        let radios = MODES.into_iter().enumerate().map(|(position, mode)| {
            Radio::new(mode.as_str())
                .label(mode_label(mode))
                .debug_selector(move || speaker_mode_selector(mode).to_owned())
                .key_context(RADIO_CONTEXT)
                .on_action(cx.listener(move |form, _: &PreviousItem, window, cx| {
                    form.step_mode(position, CursorDirection::Previous, window, cx);
                }))
                .on_action(cx.listener(move |form, _: &NextItem, window, cx| {
                    form.step_mode(position, CursorDirection::Next, window, cx);
                }))
        });
        div()
            .id("group-speaker-mode")
            .role(Role::Group)
            .aria_label(MODE_LABEL)
            .child(
                RadioGroup::horizontal("group-speaker-modes")
                    .children(radios)
                    .selected_index(MODES.iter().position(|mode| *mode == self.mode))
                    .on_click(cx.listener(|form, position: &usize, _, cx| {
                        if let Some(&mode) = MODES.get(*position) {
                            form.set_mode(mode, cx);
                        }
                    })),
            )
    }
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
