//! The mention drawer: the characters matching the mention typed in the composer, resting on the
//! composer card's top edge and floating over the chat and the docked banner, as the command
//! drawer does. The composer's text is its query (see
//! [`MentionSuggestions::for_text`](crate::mention_suggestions::MentionSuggestions::for_text)).
//!
//! In a group it lists the cast, and choosing a member puts a mention chip in place of what was
//! typed: an atomic token of the composer whose text is the member's plain name, so the stored
//! message holds the name, and which makes sending a forced turn of that member. A draft holds one
//! chip; an `@` typed after it is plain text. In a one-character chat it lists that character, and
//! choosing it types the plain name.
//!
//! The composer keeps the keyboard focus: Up and Down move the highlighted row, Tab or Enter
//! chooses it, and Escape closes the drawer and keeps the text. Clicking a row chooses it.

use std::ops::Range;

use adamantine_core::character::CharacterId;
use gpui::{
    App, Context, Div, ParentElement as _, Stateful, StatefulInteractiveElement as _, Window,
};
use gpui_component::input::{InlineToken, InlineTokenError, InputContent};
use gpui_kit_assets::IconName;

use super::ChatView;
use super::command_drawer::{DrawerOption, drawer_row, row_layout};
use crate::mention_suggestions::{Mention, MentionSuggestions};

pub const MENTION_DRAWER_SELECTOR: &str = "mention-drawer";

const TITLE: &str = "Mention drawer";
const HEADING: &str = "Characters";
/// What a cast member's row says choosing it does.
const CHIP_DETAIL: &str = "Replies next";
/// What the one character's row of a one-character chat says choosing it does.
const NAME_DETAIL: &str = "Inserts the name";
/// What follows a chosen mention, so typing goes on after it.
const AFTER_MENTION: &str = " ";

/// Names the drawer row of the character called `name`.
pub fn mention_row_selector(name: &str) -> String {
    format!("mention-drawer-row-{name}")
}

/// The mention chip of a draft being sent.
pub(super) struct DraftMention {
    pub(super) speaker: CharacterId,
    /// Where the chip's name is in the text sent.
    pub(super) range: Range<usize>,
    /// Whether the draft holds text besides the chip, which is then posted.
    pub(super) posts: bool,
}

/// What a row says choosing `mention` does.
fn detail_of(mention: &Mention) -> &'static str {
    match mention.speaker {
        Some(_) => CHIP_DETAIL,
        None => NAME_DETAIL,
    }
}

/// The mention chip of `speaker`, whose text is the plain `name`.
fn mention_chip(speaker: &CharacterId, name: &str) -> InlineToken {
    InlineToken::new(speaker.to_string(), name.to_owned()).with_label(format!("@{name}"))
}

/// `text` as the composer takes it, with the mention chip of `chip`'s member over the name at its
/// range when there is one. Errors with the reason the chip cannot be placed when the range does
/// not hold a whole name in `text`.
pub(super) fn with_chip(
    text: &str,
    chip: Option<(&CharacterId, Range<usize>)>,
) -> Result<InputContent, InlineTokenError> {
    let plain = InputContent::new(text.to_owned());
    let Some((speaker, range)) = chip else {
        return Ok(plain);
    };
    let name = text
        .get(range.clone())
        .ok_or(InlineTokenError::InvalidRange)?;
    plain.with_token(range, mention_chip(speaker, name))
}

impl ChatView {
    /// The names the mention drawer lists, in the order shown. Empty while it is closed.
    pub fn mention_drawer_names(&self) -> Vec<String> {
        self.mentions.as_ref().map_or_else(Vec::new, |mentions| {
            mentions
                .mentions()
                .iter()
                .map(|mention| mention.name.clone())
                .collect()
        })
    }

    /// The rows of the mention drawer as assistive technology hears them, in the order shown:
    /// each name with what choosing it does. Empty while it is closed.
    pub fn mention_drawer_options(&self) -> Vec<DrawerOption> {
        self.mentions.as_ref().map_or_else(Vec::new, |mentions| {
            let selected = mentions.selected_index();
            mentions
                .mentions()
                .iter()
                .enumerate()
                .map(|(index, mention)| {
                    DrawerOption::new(&mention.name, detail_of(mention), index == selected)
                })
                .collect()
        })
    }

    /// The name of the member the composer's mention chip names, while it holds one.
    pub fn composer_mention(&self, cx: &App) -> Option<String> {
        self.composer
            .read(cx)
            .tokens()
            .first()
            .map(|span| span.token().text().to_string())
    }

    /// What `@` offers in the open session: its cast in a group, or its one character.
    fn offered_mentions(&self) -> Vec<Mention> {
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        if shown.speaker_mode.is_some() {
            shown
                .authors
                .cast_members()
                .into_iter()
                .map(|(id, name)| Mention {
                    name: name.to_owned(),
                    speaker: Some(id.clone()),
                })
                .collect()
        } else {
            shown
                .authors
                .character_name()
                .map(|name| Mention {
                    name: name.to_owned(),
                    speaker: None,
                })
                .into_iter()
                .collect()
        }
    }

    /// Opens the mention drawer on the characters matching the mention typed before the caret,
    /// or closes it when there is none or the draft already holds a mention chip.
    pub(super) fn list_mentions_for_draft(&mut self, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        self.mentions = if composer.tokens().is_empty() {
            MentionSuggestions::for_text(
                &composer.value(),
                composer.cursor(),
                &self.offered_mentions(),
            )
        } else {
            None
        };
        self.drawer_scroll.scroll_to_item(0);
        cx.notify();
    }

    /// Moves the highlighted mention by `delta`. Returns whether the drawer was open to take it.
    pub(super) fn move_mention(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(mentions) = self.mentions.as_mut() else {
            return false;
        };
        mentions.move_selection(delta);
        self.drawer_scroll.scroll_to_item(mentions.selected_index());
        cx.stop_propagation();
        cx.notify();
        true
    }

    /// Chooses the highlighted mention. Returns whether the drawer was open to choose from.
    pub(super) fn take_selected_mention(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self
            .mentions
            .as_ref()
            .map(MentionSuggestions::selected_index)
        else {
            return false;
        };
        self.choose_mention(index, window, cx);
        true
    }

    /// Puts the mention of row `index` in place of what was typed for it, followed by a space:
    /// a mention chip in a group, the plain name otherwise. A chip the composer refuses is said
    /// under the messages and leaves the text as typed.
    fn choose_mention(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mentions) = self.mentions.take() else {
            return;
        };
        let Some(mention) = mentions.mentions().get(index).cloned() else {
            return;
        };
        let typed = mentions.typed();
        let inserted = self.composer.update(cx, |composer, cx| {
            match &mention.speaker {
                Some(speaker) => composer.replace_range_with_token(
                    typed,
                    mention_chip(speaker, &mention.name),
                    window,
                    cx,
                )?,
                None => {
                    composer.set_selected_range(typed, cx);
                    composer.replace(mention.name.clone(), window, cx);
                }
            }
            composer.insert(AFTER_MENTION, window, cx);
            Ok::<(), InlineTokenError>(())
        });
        window.focus(&self.composer_focus(cx), cx);
        self.draft_changed(cx);
        if let Err(error) = inserted {
            tracing::error!(error = %error, "chat_view.mention_chip");
            self.show_note(format!("The mention could not be inserted: {error}"), cx);
        }
    }

    /// The mention chip of the composer's `text` as sent, which is `body`, a suffix of it: its
    /// member, where its name is in `body`, and whether anything else is there to post. `None`
    /// outside a group, without a chip, or for a chip whose member has left the cast.
    pub(super) fn draft_mention(&self, text: &str, body: &str, cx: &App) -> Option<DraftMention> {
        let shown = self.shown.as_ref()?;
        shown.speaker_mode?;
        let composer = self.composer.read(cx);
        let span = composer.tokens().first()?;
        let speaker = shown
            .authors
            .cast_members()
            .into_iter()
            .map(|(id, _)| id)
            .find(|id| id.to_string() == span.token().id().as_ref())?
            .clone();
        let cut = text.len() - body.len();
        let chip = span.range();
        let range = chip.start.checked_sub(cut)?..chip.end - cut;
        let posts = !(body[..range.start].trim().is_empty() && body[range.end..].trim().is_empty());
        Some(DraftMention {
            speaker,
            range,
            posts,
        })
    }

    pub(super) fn mention_drawer_element(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let mentions = self.mentions.as_ref()?;
        let options = self.mention_drawer_options();
        let rows = mentions
            .mentions()
            .iter()
            .zip(options)
            .enumerate()
            .map(|(index, (mention, option))| {
                drawer_row(("mention-drawer-row", index), option, cx)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.choose_mention(index, window, cx);
                    }))
                    .child(row_layout(
                        mention_row_selector(&mention.name),
                        Some(IconName::UserRound),
                        &mention.name,
                        detail_of(mention),
                        cx,
                    ))
            })
            .collect();
        let rows = self.drawer_rows("mention-drawer-rows", HEADING, rows);
        Some(self.floating_drawer(MENTION_DRAWER_SELECTOR, TITLE, HEADING, rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn a_refused_mention_goes_back_as_a_chip_over_its_name() {
        let bob = CharacterId::from_uuid(Uuid::nil());

        let content = with_chip("Bob hi", Some((&bob, 0..3))).expect("the chip fits its name");

        let spans: Vec<(usize, usize)> = content
            .tokens()
            .iter()
            .map(|span| (span.range().start, span.range().end))
            .collect();
        assert_eq!(spans, [(0, 3)]);
    }

    #[test]
    fn a_chip_whose_range_holds_no_name_is_an_error() {
        let bob = CharacterId::from_uuid(Uuid::nil());

        let error = with_chip("Bob", Some((&bob, 0..9))).expect_err("the range is past the text");

        assert_eq!(error, InlineTokenError::InvalidRange);
    }
}
