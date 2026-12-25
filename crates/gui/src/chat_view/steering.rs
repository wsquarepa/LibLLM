//! Steering a group's turns: forced turns, `/next`, and the "Who speaks next?" banner, which
//! floats over the messages when a turn chain ends with the choice of the next speaker left to
//! the user.

use adamantine_app::chat::turn::{Ask, TurnEnd};
use adamantine_app::sessions::NextSpeaker;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Pixels, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::ChatView;
use super::dock::{
    BANNER_GAP, BANNER_PADDING_BOTTOM, BANNER_PADDING_TOP, BUTTON_HEIGHT, TITLE_LINE_HEIGHT,
    banner_button, banner_with_icon, floating_banner,
};

/// Names the live region that holds the "Who speaks next?" banner, which announces it.
pub const WHO_SPEAKS_NEXT_STATUS_SELECTOR: &str = "who-speaks-next-status";
/// Names the banner's Next button.
pub const NEXT_ROUND_SELECTOR: &str = "who-speaks-next-next";

const TITLE: &str = "Who speaks next?";
const NEXT_LABEL: &str = "Next";
const CHOICES_ID: &str = "chat-who-speaks-choices";
const BANNER_BORDER: Pixels = px(1.);

/// Names the banner's button of the cast member at `index` in the cast.
pub fn speaker_choice_selector(index: usize) -> String {
    format!("who-speaks-next-{index}")
}

/// What the "Who speaks next?" banner offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeakerChoices {
    /// A button per cast member, in cast order, each a forced turn that posts nothing.
    pub members: Vec<String>,
    /// Whether Next, which runs the turn chain again in a new round, is offered: only when that
    /// round finds a member to speak. Directed mode never picks a speaker, and with every member
    /// muted Next would only ask again, so neither has it.
    pub next: bool,
}

/// Whether a turn chain that ended with `end`, in speaker `mode`, after storing `replies`
/// replies, leaves the choice of the next speaker to the user: nobody was eligible to give the
/// chain any reply, or Directed mode handed the turn back without anyone replying. A chain that
/// handed back after its round, reached the turn cap or spent its time budget ended normally and
/// asks nothing.
fn asks_who_speaks(end: &TurnEnd, mode: ChatMode, replies: usize) -> bool {
    match end {
        TurnEnd::NoMemberEligible => true,
        TurnEnd::HandedBack => mode == ChatMode::Directed && replies == 0,
        _ => false,
    }
}

impl ChatView {
    /// What the "Who speaks next?" banner offers, while it is shown.
    pub fn who_speaks_next(&self) -> Option<SpeakerChoices> {
        if !self.open.asking_who_speaks {
            return None;
        }
        let shown = self.open.session.as_ref()?;
        shown.speaker_mode?;
        Some(SpeakerChoices {
            members: shown
                .authors
                .cast_members()
                .into_iter()
                .map(|(_, name)| name.to_owned())
                .collect(),
            next: shown.next_speaker != NextSpeaker::Nobody,
        })
    }

    /// What assistive technology is told as the banner appears, while it is shown.
    pub fn who_speaks_next_announcement(&self) -> Option<&'static str> {
        self.who_speaks_next().map(|_| TITLE)
    }

    /// Shows the banner when the turn chain that ended with `end` leaves the choice of the next
    /// speaker to the user.
    pub(super) fn ask_who_speaks_after(&mut self, end: &TurnEnd) {
        let mode = self.speaker_mode();
        let replies = self
            .open
            .turn
            .running()
            .map_or(0, |running| running.replies);
        if mode.is_some_and(|mode| asks_who_speaks(end, mode, replies)) {
            self.open.asking_who_speaks = true;
        }
    }

    /// Hides the banner once the user types a message. A command or a mention being typed opens
    /// a drawer in the banner's place instead, since a mention answers it.
    pub(super) fn hide_who_speaks_next_for_typing(&mut self, cx: &mut Context<Self>) {
        let typing_a_message =
            self.drawer.is_none() && !self.composer.read(cx).value().trim().is_empty();
        if self.open.asking_who_speaks && typing_a_message {
            self.open.asking_who_speaks = false;
            cx.notify();
        }
    }

    /// Starts a new round and runs the group's turn chain again from the head.
    pub(super) fn next_round(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(Ask::Answer { speaker: None }.into(), window, cx);
    }

    /// Has `speaker` reply once, posting nothing.
    fn force_turn(&mut self, speaker: CharacterId, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.composer_focus(cx), cx);
        let ask = Ask::Answer {
            speaker: Some(speaker),
        };
        self.begin(ask.into(), window, cx);
    }

    /// The banner in a live region, so that its appearing is announced. While no reply can be asked
    /// for it stays, so the choice is still seen to be pending, but its buttons are disabled and say
    /// why.
    pub(super) fn who_speaks_next_banner(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let announcement = self.who_speaks_next_announcement()?;
        let choices = self.who_speaks_next()?;
        let buttons =
            self.open.session.as_ref()?.authors.cast_members().len() + usize::from(choices.next);
        self.rooms
            .choice_focus
            .resize_with(buttons, || cx.focus_handle().tab_stop(true));
        let focus = self.rooms.choice_focus.clone();
        let shown = self.open.session.as_ref()?;
        let blocked = self.holds_request(cx).map(|blocked| blocked.reason());
        let available = |button: Button| {
            button
                .disabled(blocked.is_some())
                .when_some(blocked.clone(), |button, reason| button.tooltip(reason))
        };
        let members = shown
            .authors
            .cast_members()
            .into_iter()
            .enumerate()
            .map(|(index, (speaker, name))| {
                let speaker = speaker.clone();
                available(banner_button(
                    speaker_choice_selector(index),
                    name.to_owned(),
                ))
                .track_focus(&focus[index])
                .outline()
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.force_turn(speaker.clone(), window, cx);
                }))
            })
            .collect::<Vec<_>>();
        let next = choices.next.then(|| {
            available(banner_button(NEXT_ROUND_SELECTOR, NEXT_LABEL))
                .track_focus(&focus[buttons - 1])
                .primary()
                .on_click(cx.listener(|view, _, window, cx| view.next_round(window, cx)))
        });
        let icon_colour = cx.theme().muted_foreground;
        let banner = banner_with_icon(IconName::Users, icon_colour, TITLE, None, cx);
        let names = h_flex()
            .on_children_prepainted(self.reveal_focused(focus, self.rooms.choices.clone(), cx))
            .flex_wrap()
            .gap(BANNER_GAP)
            .children(members)
            .children(next);
        // In a low pane the names scroll, under a title that stays.
        let banner = floating_banner(banner, cx).min_h_0().child(
            div()
                .id(CHOICES_ID)
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.rooms.choices)
                .child(names),
        );
        let (view, room) = (cx.entity(), self.open.who_speaks_room);
        let choices = self.rooms.choices.clone();
        Some(
            v_flex()
                .on_children_prepainted(move |drawn, window, cx| {
                    if let Some(height) = drawn
                        .first()
                        .map(|banner| banner.size.height + choices.max_offset().y)
                        && height != room
                    {
                        let view = view.clone();
                        window.defer(cx, move |_, cx| {
                            view.update(cx, |view, cx| {
                                view.open.who_speaks_room = height;
                                cx.notify();
                            });
                        });
                    }
                })
                .id(WHO_SPEAKS_NEXT_STATUS_SELECTOR)
                .debug_selector(|| WHO_SPEAKS_NEXT_STATUS_SELECTOR.to_owned())
                .role(gpui::Role::Status)
                .aria_label(announcement)
                .child(banner),
        )
    }
}

/// The height of the banner with one row of names, the least room it is given.
pub(super) fn who_speaks_least_height() -> Pixels {
    BANNER_BORDER
        + BANNER_PADDING_TOP
        + TITLE_LINE_HEIGHT
        + BANNER_GAP
        + BUTTON_HEIGHT
        + BANNER_PADDING_BOTTOM
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_eligible_asks_in_every_mode() {
        for mode in [
            ChatMode::ActionValue,
            ChatMode::WeightedRandom,
            ChatMode::RoundRobin,
            ChatMode::Directed,
        ] {
            assert!(
                asks_who_speaks(&TurnEnd::NoMemberEligible, mode, 0),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn a_hand_back_asks_only_in_directed_mode_and_only_without_a_reply() {
        assert!(asks_who_speaks(&TurnEnd::HandedBack, ChatMode::Directed, 0));
        assert!(!asks_who_speaks(
            &TurnEnd::HandedBack,
            ChatMode::Directed,
            1
        ));
        assert!(!asks_who_speaks(
            &TurnEnd::HandedBack,
            ChatMode::RoundRobin,
            0
        ));
        assert!(!asks_who_speaks(
            &TurnEnd::HandedBack,
            ChatMode::WeightedRandom,
            1
        ));
        assert!(!asks_who_speaks(
            &TurnEnd::HandedBack,
            ChatMode::ActionValue,
            2
        ));
    }

    #[test]
    fn the_turn_cap_the_time_budget_and_failures_never_ask() {
        for end in [
            TurnEnd::TurnCap,
            TurnEnd::TimeBudgetSpent,
            TurnEnd::Stopped { node_id: None },
            TurnEnd::EmptyReply,
        ] {
            assert!(!asks_who_speaks(&end, ChatMode::Directed, 0), "{end:?}");
        }
    }
}
