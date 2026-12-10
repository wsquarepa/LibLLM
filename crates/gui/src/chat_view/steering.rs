//! Steering a group's turns: forced turns, `/next`, and the "Who speaks next?" banner, which
//! floats over the messages when a turn chain ends with the choice of the next speaker left to
//! the user.

use std::ops::Range;

use adamantine_app::attachments::Attachment;
use adamantine_app::chat::turn_chain::ChainEnd;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::dock::{BANNER_GAP, banner_button, banner_with_icon, floating_banner};
use super::{ChatView, Request};

/// Names the live region that holds the "Who speaks next?" banner, which announces it.
pub const WHO_SPEAKS_NEXT_STATUS_SELECTOR: &str = "who-speaks-next-status";
/// Names the banner's Next button.
pub const NEXT_ROUND_SELECTOR: &str = "who-speaks-next-next";

const TITLE: &str = "Who speaks next?";
const NEXT_LABEL: &str = "Next";
pub(super) const NEXT_TAKES_NO_NAME: &str =
    "/next takes no name: type @ and a name to choose who speaks.";
const NEXT_OUTSIDE_A_GROUP: &str = "/next works only in a group chat.";
const DIRECTED_NEXT: &str = "In Directed mode nobody speaks until you choose: type @ and a name.";
const NOT_CONNECTED: &str = "The app is not connected, so nobody can speak.";

/// Names the banner's button of the cast member at `index` in the cast.
pub fn speaker_choice_selector(index: usize) -> String {
    format!("who-speaks-next-{index}")
}

/// The message a forced turn posts before its speaker replies.
#[derive(Clone)]
pub(super) struct ForcedMessage {
    pub(super) text: String,
    pub(super) attachments: Vec<Attachment>,
    /// Where the speaker's name is in `text`, which was typed as a mention chip.
    pub(super) mention: Range<usize>,
}

/// Whether the "Who speaks next?" banner is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WhoSpeaksNext {
    Hidden,
    Shown,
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
fn asks_who_speaks(end: &ChainEnd, mode: ChatMode, replies: usize) -> bool {
    match end {
        ChainEnd::NoMemberEligible => true,
        ChainEnd::HandedBack => mode == ChatMode::Directed && replies == 0,
        _ => false,
    }
}

impl ChatView {
    /// What the "Who speaks next?" banner offers, while it is shown.
    pub fn who_speaks_next(&self) -> Option<SpeakerChoices> {
        if self.who_speaks_next == WhoSpeaksNext::Hidden {
            return None;
        }
        let shown = self.shown.as_ref()?;
        shown.speaker_mode?;
        Some(SpeakerChoices {
            members: shown
                .authors
                .cast_members()
                .into_iter()
                .map(|(_, name)| name.to_owned())
                .collect(),
            next: shown.new_round_speaks,
        })
    }

    /// What assistive technology is told as the banner appears, while it is shown.
    pub fn who_speaks_next_announcement(&self) -> Option<&'static str> {
        self.who_speaks_next().map(|_| TITLE)
    }

    /// Shows the banner when the turn chain that ended with `end` leaves the choice of the next
    /// speaker to the user.
    pub(super) fn ask_who_speaks_after(&mut self, end: &ChainEnd) {
        let mode = self.shown.as_ref().and_then(|shown| shown.speaker_mode);
        let replies = self
            .generation
            .as_ref()
            .map_or(0, |generation| generation.chain_replies);
        if mode.is_some_and(|mode| asks_who_speaks(end, mode, replies)) {
            self.who_speaks_next = WhoSpeaksNext::Shown;
        }
    }

    /// Hides the banner once the user types a message. A command or a mention being typed opens
    /// a drawer in the banner's place instead, since a mention answers it.
    pub(super) fn hide_who_speaks_next_for_typing(&mut self, cx: &mut Context<Self>) {
        let typing_a_message = self.suggestions.is_none()
            && self.mentions.is_none()
            && !self.composer.read(cx).value().trim().is_empty();
        if self.who_speaks_next == WhoSpeaksNext::Shown && typing_a_message {
            self.who_speaks_next = WhoSpeaksNext::Hidden;
            cx.notify();
        }
    }

    /// Starts a new round and runs the group's turn chain again from the head (the /next
    /// command). Outside a group, in Directed mode, which never picks a speaker, and without a
    /// connection, it is refused in a note.
    pub fn next_round(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.shown.as_ref().and_then(|shown| shown.speaker_mode);
        match mode {
            None => self.show_note(NEXT_OUTSIDE_A_GROUP, cx),
            Some(ChatMode::Directed) => self.show_note(DIRECTED_NEXT, cx),
            Some(_) if self.connection.is_none() => self.show_note(NOT_CONNECTED, cx),
            Some(_) => self.begin(Request::Next, window, cx),
        }
    }

    /// Has `speaker` reply once, posting nothing.
    fn force_turn(&mut self, speaker: CharacterId, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.composer_focus(cx), cx);
        self.begin(
            Request::Forced {
                speaker,
                message: None,
            },
            window,
            cx,
        );
    }

    /// The banner in a live region, so that its appearing is announced. Without a connection it
    /// stays, so the choice is still seen to be pending, but its buttons are disabled and say
    /// why.
    pub(super) fn who_speaks_next_banner(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let announcement = self.who_speaks_next_announcement()?;
        let choices = self.who_speaks_next()?;
        let shown = self.shown.as_ref()?;
        let disconnected = self.connection.is_none();
        let available = |button: Button| {
            button
                .disabled(disconnected)
                .when(disconnected, |button| button.tooltip(NOT_CONNECTED))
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
                .outline()
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.force_turn(speaker.clone(), window, cx);
                }))
            })
            .collect::<Vec<_>>();
        let next = choices.next.then(|| {
            available(banner_button(NEXT_ROUND_SELECTOR, NEXT_LABEL))
                .primary()
                .on_click(cx.listener(|view, _, window, cx| view.next_round(window, cx)))
        });
        let icon_colour = cx.theme().muted_foreground;
        let banner = banner_with_icon(IconName::Users, icon_colour, TITLE, None, cx);
        let banner = floating_banner(banner, cx).child(
            h_flex()
                .flex_wrap()
                .gap(BANNER_GAP)
                .children(members)
                .children(next),
        );
        Some(
            v_flex()
                .id(WHO_SPEAKS_NEXT_STATUS_SELECTOR)
                .debug_selector(|| WHO_SPEAKS_NEXT_STATUS_SELECTOR.to_owned())
                .role(gpui::Role::Status)
                .aria_label(announcement)
                .child(banner),
        )
    }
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
                asks_who_speaks(&ChainEnd::NoMemberEligible, mode, 0),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn a_hand_back_asks_only_in_directed_mode_and_only_without_a_reply() {
        assert!(asks_who_speaks(
            &ChainEnd::HandedBack,
            ChatMode::Directed,
            0
        ));
        assert!(!asks_who_speaks(
            &ChainEnd::HandedBack,
            ChatMode::Directed,
            1
        ));
        assert!(!asks_who_speaks(
            &ChainEnd::HandedBack,
            ChatMode::RoundRobin,
            0
        ));
        assert!(!asks_who_speaks(
            &ChainEnd::HandedBack,
            ChatMode::WeightedRandom,
            1
        ));
        assert!(!asks_who_speaks(
            &ChainEnd::HandedBack,
            ChatMode::ActionValue,
            2
        ));
    }

    #[test]
    fn the_turn_cap_the_time_budget_and_failures_never_ask() {
        for end in [
            ChainEnd::TurnCap,
            ChainEnd::TimeBudgetSpent,
            ChainEnd::Stopped { node_id: None },
            ChainEnd::EmptyReply,
        ] {
            assert!(!asks_who_speaks(&end, ChatMode::Directed, 0), "{end:?}");
        }
    }
}
