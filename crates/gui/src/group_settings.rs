//! A group chat's settings: a talkativeness slider for each member, the speaker mode and the
//! optional Scenario.
//!
//! The new-chat wizard supplies the cast and reads the settings when creating the session.
//! A slider shows the nearest notch without changing the chosen value until the user moves it.
//!
//! The speaker modes are one radio group and one tab stop (`crate::radio_group`).

use std::collections::HashMap;

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    ChatMode, DEFAULT_TALKATIVENESS, notch_to_talkativeness, talkativeness_notches,
    talkativeness_to_notch,
};
use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, Pixels, Render, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{h_flex, v_flex};

use crate::cast::CastMember;
use crate::detail_panel::{hint, section_label};
use crate::dialog_controls::{columns, pointer_slider, room};
use crate::feedback_line::beside;
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
use crate::radio_group::{RadioOption, radio_group};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const SCENARIO_SELECTOR: &str = "group-scenario";
pub const SCENARIO_EXPAND_SELECTOR: &str = "group-scenario-expand";
const SCENARIO_SELECTORS: LongTextSelectors =
    LongTextSelectors::new(SCENARIO_SELECTOR, SCENARIO_EXPAND_SELECTOR);
const SCENARIO_LABEL: &str = "Scenario";
const TALKATIVENESS_HEADING: &str = "Talkativeness";
const MODE_LABEL: &str = "Speaker mode";

/// The speaker modes in the order offered.
const MODES: [ChatMode; 4] = [
    ChatMode::ActionValue,
    ChatMode::WeightedRandom,
    ChatMode::RoundRobin,
    ChatMode::Directed,
];

const SECTION_GAP: Pixels = px(8.);
const ROW_GAP: Pixels = px(8.);
const NAME_MIN_WIDTH: Pixels = px(120.);
const NAME_MAX_WIDTH: Pixels = px(200.);
/// Large beside the slider's factor of 1, so that the name gives way first.
const NAME_SHRINK: f32 = 1000.;
const SLIDER_MIN_WIDTH: Pixels = px(160.);
/// Fits "100%".
const VALUE_WIDTH: Pixels = px(40.);
/// Fits "100% share".
const SHARE_WIDTH: Pixels = px(72.);
const DISABLED_OPACITY: f32 = 0.5;

/// Names the slider of the member at `position` in the cast so headless tests can click it.
pub fn talkativeness_slider_selector(position: usize) -> String {
    format!("group-talkativeness-{position}")
}

/// Names the talkativeness row's name of the member at `position` in the cast.
pub fn talkativeness_name_selector(position: usize) -> String {
    format!("group-talkativeness-{position}-name")
}

/// Names the line that says why the sliders are off.
pub const TALKATIVENESS_OFF_SELECTOR: &str = "group-talkativeness-off";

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
        ChatMode::ActionValue => "By talkativeness",
        ChatMode::WeightedRandom => "Weighted random",
        ChatMode::RoundRobin => "Round robin",
        ChatMode::Directed => "Directed",
    }
}

/// How `mode` picks the next speaker.
fn mode_tooltip(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::ActionValue => "Each waits their turn, and the more talkative wait less.",
        ChatMode::WeightedRandom => "Drawn at random, the more talkative more often.",
        ChatMode::RoundRobin => "Each replies in turn, in cast order.",
        ChatMode::Directed => "You choose who speaks next.",
    }
}

fn percent(part: f32) -> u32 {
    (part * 100.).round() as u32
}

/// Each value's share of their total, in whole percent. All zeros when nothing is shared out.
fn share_percentages(values: &[f32]) -> Vec<u32> {
    let total: f32 = values.iter().sum();
    values
        .iter()
        .map(|value| {
            if total > 0. {
                percent(value / total)
            } else {
                0
            }
        })
        .collect()
}

/// A column of the figures beside the sliders, which holds its place when it is empty.
fn reading_column(width: Pixels) -> Div {
    h_flex().w(width).flex_shrink_0().justify_end()
}

/// A group's cast and settings as the user chose them, to be stored.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupChoices {
    /// In cast order.
    pub(crate) members: Vec<CharacterId>,
    /// By member name.
    pub(crate) talkativeness: HashMap<String, f32>,
    pub(crate) chat_mode: ChatMode,
    pub(crate) scenario: String,
}

/// What is read beside a member's slider.
struct Reading {
    /// The talkativeness.
    value: String,
    /// The share of the group's, in a mode that goes by it.
    share: Option<String>,
}

impl Reading {
    fn spoken(&self) -> String {
        match &self.share {
            Some(share) => format!("{}, {share}", self.value),
            None => self.value.clone(),
        }
    }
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

    /// Shows a slider for each of `members`, in order. A member shown before keeps the
    /// talkativeness chosen for it; a new one starts on [`DEFAULT_TALKATIVENESS`].
    pub(crate) fn set_members(&mut self, members: &[CastMember], cx: &mut Context<Self>) {
        let chosen: HashMap<CharacterId, f32> = self
            .members
            .drain(..)
            .map(|member| (member.id, member.talkativeness))
            .collect();
        let members = members
            .iter()
            .map(|member| {
                let chosen = chosen.get(&member.id).copied();
                (member.clone(), chosen.unwrap_or(DEFAULT_TALKATIVENESS))
            })
            .collect();
        self.show_members(members, cx);
    }

    /// Shows a slider for each of `members`, in order, at its talkativeness.
    fn show_members(&mut self, members: Vec<(CastMember, f32)>, cx: &mut Context<Self>) {
        let notches = talkativeness_notches(members.len());
        self.members = members
            .into_iter()
            .map(|(CastMember { id, name }, talkativeness)| {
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

    /// What is shown chosen.
    pub(crate) fn choices(&self, cx: &App) -> GroupChoices {
        let members = self.members.iter().map(|member| member.id.clone());
        GroupChoices {
            members: members.collect(),
            talkativeness: self.talkativeness(),
            chat_mode: self.chat_mode(),
            scenario: self.scenario(cx),
        }
    }

    pub fn chat_mode(&self) -> ChatMode {
        self.mode
    }

    /// What is read beside each member's slider, in cast order: its talkativeness, and what share
    /// that is of the group's in a mode that goes by it.
    pub fn readings(&self) -> Vec<String> {
        self.member_readings().iter().map(Reading::spoken).collect()
    }

    fn member_readings(&self) -> Vec<Reading> {
        let values: Vec<f32> = self
            .members
            .iter()
            .map(|member| member.talkativeness)
            .collect();
        values
            .iter()
            .zip(share_percentages(&values))
            .map(|(value, share)| Reading {
                value: format!("{}%", percent(*value)),
                share: self
                    .mode
                    .uses_talkativeness()
                    .then(|| format!("{share}% share")),
            })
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

    fn sliders(&self) -> impl IntoElement + use<> {
        let disabled = !self.mode.uses_talkativeness();
        let readings = self.member_readings();
        let rows =
            self.members
                .iter()
                .zip(readings)
                .enumerate()
                .map(|(position, (member, reading))| {
                    let spoken = reading.spoken();
                    h_flex()
                        .gap(ROW_GAP)
                        .text_size(SUPPORTING_SIZE)
                        .when(disabled, |row| row.opacity(DISABLED_OPACITY))
                        .child(
                            tooltipped(
                                talkativeness_name_selector(position),
                                Some(member.name.clone()),
                                div().truncate().child(member.name.clone()),
                            )
                            // Every row has the same basis, so the sliders line up. A row short
                            // of room takes it from the name first, down to its minimum.
                            .flex_basis(NAME_MAX_WIDTH)
                            .flex_shrink(NAME_SHRINK)
                            .min_w(NAME_MIN_WIDTH),
                        )
                        .child(
                            div()
                                .debug_selector(move || talkativeness_slider_selector(position))
                                .flex_basis(SLIDER_MIN_WIDTH)
                                .flex_grow(1.)
                                .min_w_0()
                                .child(pointer_slider(
                                    Slider::new(&member.slider)
                                        .disabled(disabled)
                                        .accessibility_label(format!(
                                            "Talkativeness of {}, {spoken}",
                                            member.name
                                        )),
                                )),
                        )
                        .child(reading_column(VALUE_WIDTH).child(reading.value))
                        .child(reading_column(SHARE_WIDTH).children(reading.share))
                });
        v_flex().gap(SECTION_GAP).children(rows)
    }

    fn modes(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let options = MODES.map(|mode| RadioOption {
            id: mode.as_str(),
            label: mode_label(mode),
            selector: speaker_mode_selector(mode),
            tooltip: Some(mode_tooltip(mode)),
        });
        let chosen = MODES
            .iter()
            .position(|mode| *mode == self.mode)
            .unwrap_or(0);
        radio_group(
            "group-speaker-modes",
            MODE_LABEL,
            &options,
            chosen,
            &self.mode_focus,
            |form: &mut Self, position, cx| {
                if let Some(&mode) = MODES.get(position) {
                    form.set_mode(mode, cx);
                }
            },
            cx,
        )
    }
}

impl Render for GroupSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_expanded(cx) {
            return room().child(self.scenario.clone());
        }
        // Beside the heading, so that the rows stay where they are when it comes and goes.
        let idle = (!self.mode.uses_talkativeness()).then(|| {
            hint(format!("Not used by {}", mode_label(self.mode)), cx)
                .debug_selector(|| TALKATIVENESS_OFF_SELECTOR.to_owned())
        });
        let talkativeness = v_flex()
            .gap(SECTION_GAP)
            .child(beside(section_label(TALKATIVENESS_HEADING, cx), idle))
            .child(self.sliders());
        let speaking = v_flex()
            .gap(SECTION_GAP)
            .child(section_label(MODE_LABEL, cx))
            .child(self.modes(cx))
            .child(self.scenario.clone());
        columns([talkativeness, speaking])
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
