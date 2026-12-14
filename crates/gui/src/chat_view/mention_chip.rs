//! The mention chip: an atomic token of the composer that stands for a cast member and whose text is
//! the member's plain name, so the stored message holds the name. Sending a draft that holds one is
//! a forced turn of that member. A draft holds one chip; an `@` typed after it is plain text. In a
//! one-character chat a mention types the plain name instead.

use std::ops::Range;

use adamantine_core::character::CharacterId;
use gpui::{App, Context, Window};
use gpui_component::input::{InlineToken, InlineTokenError, InputContent};

use super::ChatView;
use super::drawer::Mention;

/// What follows a chosen mention, so typing goes on after it.
const AFTER_MENTION: &str = " ";

/// The mention chip of a draft being sent.
pub(super) struct DraftMention {
    pub(super) speaker: CharacterId,
    /// Where the chip's name is in the text sent.
    pub(super) range: Range<usize>,
    /// Whether the draft holds text besides the chip, which is then posted.
    pub(super) posts: bool,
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
    /// The name of the member the composer's mention chip names, while it holds one.
    pub fn composer_mention(&self, cx: &App) -> Option<String> {
        self.composer
            .read(cx)
            .tokens()
            .first()
            .map(|span| span.token().text().to_string())
    }

    /// What `@` offers in the open session: its cast in a group, or its one character. Nothing once
    /// the draft holds a mention chip.
    pub(super) fn offered_mentions(&self, cx: &App) -> Vec<Mention> {
        let Some(shown) = self.open.session.as_ref() else {
            return Vec::new();
        };
        if !self.composer.read(cx).tokens().is_empty() {
            return Vec::new();
        }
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

    /// Puts `mention` in place of `typed`, what was typed for it, followed by a space: a mention chip
    /// in a group, the plain name otherwise. A chip the composer refuses is said in a note and
    /// leaves the text as typed.
    pub(super) fn insert_mention(
        &mut self,
        mention: &Mention,
        typed: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let shown = self.open.session.as_ref()?;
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
