//! The Prompt chip's author's note: the text, the depth and the pin the user edits in its menu,
//! and the card's own note shown beside them. Nothing is a draft: the text is stored when its
//! field loses focus or the menu closes, and the depth and the pin when they change.

use adamantine_app::session_prompt::{CardNote, InvalidNoteDepth, parse_note_depth};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Styled as _, Subscription, WeakEntity, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};

use super::menu::{SECTION_PADDING, muted_line};
use super::{ChipEvent, ComposerChips, PendingNote};
use crate::feedback_line::{Tone, feedback_line};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
use crate::theme::type_scale::SECONDARY_SIZE;

/// Names the note's text field.
pub const PROMPT_NOTE_SELECTOR: &str = "prompt-note";
pub const PROMPT_NOTE_EXPAND_SELECTOR: &str = "prompt-note-expand";
pub const PROMPT_DEPTH_SELECTOR: &str = "prompt-note-depth";
/// Names the inline error under a depth outside the range.
pub const PROMPT_DEPTH_ERROR_SELECTOR: &str = "prompt-note-depth-error";
pub const PROMPT_PIN_SELECTOR: &str = "prompt-note-pin";
/// Names the card's own note, shown read-only.
pub const PROMPT_CARD_NOTE_SELECTOR: &str = "prompt-card-note";
pub const PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR: &str = "prompt-card-note-edit-character";
pub const PROMPT_EACH_SPEAKER_NOTE: &str = "Each speaker's card note is added on their turn";
const UNREADABLE_CARD_NOTE: &str = "The character's card cannot be read, so its note is unknown";

const NOTE_SELECTORS: LongTextSelectors =
    LongTextSelectors::new(PROMPT_NOTE_SELECTOR, PROMPT_NOTE_EXPAND_SELECTOR);
const EXPANDED_NOTE_HEIGHT: Pixels = px(280.);
const DEPTH_FIELD_WIDTH: Pixels = px(72.);
const DEPTH_HINT: &str = "0 = top";

/// Where a note lands, as the chip says it: "top" for a note pinned or at depth 0, otherwise
/// "depth N".
pub(super) fn placement(note: &AuthorNote) -> String {
    if note.at_top || note.depth == 0 {
        "top".to_owned()
    } else {
        format!("depth {}", note.depth)
    }
}

/// The text on the Prompt chip: the prompt's name, followed by where the note lands when the
/// session has one.
pub(super) fn chip_label(prompt_name: &str, note: &AuthorNote) -> String {
    if note.is_blank() {
        prompt_name.to_owned()
    } else {
        format!("{prompt_name} \u{b7} note at {}", placement(note))
    }
}

/// What the user is editing while the Prompt menu is open.
pub(super) struct NoteEditor {
    /// The session the note belongs to: the one open when the menu opened.
    session_id: String,
    text: Entity<LongTextField>,
    depth: Entity<InputState>,
    at_top: bool,
    /// The note as last handed to the owner to store, so that closing a menu whose text was
    /// already stored on blur stores nothing again.
    handed: AuthorNote,
    /// Set when storing `handed` failed, so that the next blur or close hands it over again.
    pub(super) retry: bool,
    _subscriptions: [Subscription; 2],
}

impl NoteEditor {
    pub(super) fn new(
        session_id: String,
        stored: &AuthorNote,
        window: &mut Window,
        cx: &mut Context<ComposerChips>,
    ) -> Self {
        let text = cx.new(|cx| {
            LongTextField::new(
                &stored.text,
                "Author's note",
                NOTE_SELECTORS,
                Some(EXPANDED_NOTE_HEIGHT),
                window,
                cx,
            )
        });
        let depth = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(stored.depth.to_string(), window, cx);
            input
        });
        let text_events = cx.subscribe(&text, |chips, _, event: &LongTextEvent, cx| match event {
            LongTextEvent::Blurred => chips.store_note(cx),
            LongTextEvent::Resized => cx.notify(),
            LongTextEvent::Changed => {}
        });
        let depth_events = cx.subscribe(&depth, |chips, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                chips.store_note(cx);
                cx.notify();
            }
        });
        Self {
            session_id,
            text,
            depth,
            at_top: stored.at_top,
            handed: stored.clone(),
            retry: false,
            _subscriptions: [text_events, depth_events],
        }
    }

    pub(super) fn text_focus(&self, cx: &App) -> gpui::FocusHandle {
        self.text.read(cx).focus_handle(cx)
    }

    /// The depth the field holds, or why it holds none.
    fn typed_depth(&self, cx: &App) -> Result<u32, InvalidNoteDepth> {
        parse_note_depth(self.depth.read(cx).value().as_str())
    }

    /// The note the fields hold now. A depth that is not valid keeps the stored one, which the
    /// pin may be hiding anyway.
    fn current(&self, cx: &App) -> AuthorNote {
        AuthorNote {
            text: self.text.read(cx).value(cx),
            depth: self.typed_depth(cx).unwrap_or(self.handed.depth),
            at_top: self.at_top,
        }
    }

    /// What the menu draws of the note.
    pub(super) fn section(&self, card_note: &CardNote, cx: &App) -> NoteSection {
        NoteSection {
            text: self.text.clone(),
            depth: self.depth.clone(),
            expanded: self.text.read(cx).is_expanded(),
            at_top: self.at_top,
            depth_error: if self.at_top {
                None
            } else {
                self.typed_depth(cx).err()
            },
            card_note: card_note.clone(),
        }
    }
}

impl ComposerChips {
    /// The note the open menu's fields hold and the session it belongs to, unless the owner was
    /// handed it already, which it is now: the caller stores it, and reports a failure with
    /// [`Self::note_not_stored`]. `None` without an open Prompt menu.
    pub fn take_unstored_note(&mut self, cx: &App) -> Option<(String, AuthorNote)> {
        let editor = self.menu.as_mut()?.note.as_mut()?;
        let note = editor.current(cx);
        if note == editor.handed && !editor.retry {
            return None;
        }
        editor.handed = note.clone();
        editor.retry = false;
        let session_id = editor.session_id.clone();
        self.pending_note = Some(PendingNote {
            session_id: session_id.clone(),
            note: note.clone(),
            failed: false,
        });
        Some((session_id, note))
    }

    /// Whether the open menu's fields hold a note the owner was not handed yet. One it was handed
    /// and could not store does not count.
    pub fn holds_new_note(&self, cx: &App) -> bool {
        self.menu
            .as_ref()
            .and_then(|menu| menu.note.as_ref())
            .is_some_and(|editor| editor.current(cx) != editor.handed)
    }

    /// Records that `note`, handed over for the session `session_id`, was not stored, so that the
    /// next blur or close of a menu still editing it hands it over again.
    pub fn note_not_stored(&mut self, session_id: &str, note: &AuthorNote) {
        if let Some(pending) = self.pending_note.as_mut()
            && pending.session_id == session_id
            && pending.note == *note
        {
            pending.failed = true;
        }
        if let Some(editor) = self.menu.as_mut().and_then(|menu| menu.note.as_mut())
            && editor.session_id == session_id
            && editor.handed == *note
        {
            editor.retry = true;
        }
    }

    /// Reports the note the fields hold as [`ChipEvent::AuthorNote`] unless the owner was handed
    /// it already.
    pub(super) fn store_note(&mut self, cx: &mut Context<Self>) {
        if let Some((session_id, note)) = self.take_unstored_note(cx) {
            cx.emit(ChipEvent::AuthorNote { session_id, note });
        }
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.menu.as_mut().and_then(|menu| menu.note.as_mut()) {
            editor.at_top = !editor.at_top;
            self.store_note(cx);
            cx.notify();
        }
    }

    /// Whether the keyboard focus is in the open menu's note field.
    pub fn note_focused(&self, window: &Window, cx: &App) -> bool {
        self.menu
            .as_ref()
            .and_then(|menu| menu.note.as_ref())
            .is_some_and(|editor| editor.text_focus(cx).contains_focused(window, cx))
    }

    /// The text the open menu's note field holds.
    pub fn note_text(&self, cx: &App) -> Option<String> {
        let editor = self.menu.as_ref()?.note.as_ref()?;
        Some(editor.text.read(cx).value(cx))
    }

    /// The text the open menu's depth field holds.
    pub fn note_depth_text(&self, cx: &App) -> Option<String> {
        let editor = self.menu.as_ref()?.note.as_ref()?;
        Some(editor.depth.read(cx).value().to_string())
    }
}

/// The note section of the open menu as it is drawn.
#[derive(Clone)]
pub(super) struct NoteSection {
    text: Entity<LongTextField>,
    depth: Entity<InputState>,
    pub(super) expanded: bool,
    at_top: bool,
    depth_error: Option<InvalidNoteDepth>,
    card_note: CardNote,
}

impl NoteSection {
    pub(super) fn text_field(&self) -> &Entity<LongTextField> {
        &self.text
    }

    /// The note's field, the depth and the pin, then the card's note or what stands in its place.
    /// The card's note offers to edit the card only where `offered_above`, the character the menu
    /// already offers to edit, is `None`.
    pub(super) fn drawn(
        &self,
        offered_above: Option<&CharacterId>,
        chips: &WeakEntity<ComposerChips>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let pin = {
            let chips = chips.clone();
            h_flex()
                .gap(SECTION_PADDING)
                .items_center()
                .child(
                    div()
                        .debug_selector(|| PROMPT_PIN_SELECTOR.to_owned())
                        .child(
                            Switch::new(PROMPT_PIN_SELECTOR)
                                .checked(self.at_top)
                                .accessibility_label("Pin above history")
                                .on_click(move |_, _, cx| {
                                    chips.update(cx, |chips, cx| chips.toggle_pin(cx)).ok();
                                }),
                        ),
                )
                .child(div().text_size(SECONDARY_SIZE).child("Pin above history"))
        };
        let depth = h_flex()
            .gap(SECTION_PADDING)
            .items_center()
            .child(div().text_size(SECONDARY_SIZE).child("Insert at depth"))
            .child(
                div()
                    .debug_selector(|| PROMPT_DEPTH_SELECTOR.to_owned())
                    .w(DEPTH_FIELD_WIDTH)
                    .child(
                        Input::new(&self.depth)
                            .small()
                            .aria_label("Insert at depth")
                            .disabled(self.at_top),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(match self.depth_error.as_ref() {
                        Some(error) => feedback_line(
                            PROMPT_DEPTH_ERROR_SELECTOR,
                            "Insert at depth",
                            error.to_string(),
                            Tone::Failed,
                        )
                        .into_any_element(),
                        None => muted_line(DEPTH_HINT.into(), cx).into_any_element(),
                    }),
            );
        let card = match &self.card_note {
            CardNote::None => None,
            CardNote::EachSpeaker => {
                Some(muted_line(PROMPT_EACH_SPEAKER_NOTE.into(), cx).into_any_element())
            }
            CardNote::Card { id, note } => {
                let edited = offered_above.is_none().then_some(id);
                Some(card_note(edited, note, chips, cx))
            }
            CardNote::Unreadable => {
                Some(muted_line(UNREADABLE_CARD_NOTE.into(), cx).into_any_element())
            }
        };
        [
            Some(
                div()
                    .px(SECTION_PADDING)
                    .child(self.text.clone())
                    .into_any_element(),
            ),
            Some(
                v_flex()
                    .px(SECTION_PADDING)
                    .gap(SECTION_PADDING)
                    .child(depth)
                    .child(pin)
                    .into_any_element(),
            ),
            card.map(|card| div().px(SECTION_PADDING).child(card).into_any_element()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// The card's note, read-only, with where it lands, and with the way to the card `edited` names.
fn card_note(
    edited: Option<&CharacterId>,
    note: &AuthorNote,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let heading = format!("Character's note \u{b7} {}", placement(note));
    let heading_selector = heading.clone();
    let text_selector = note.text.clone();
    v_flex()
        .debug_selector(|| PROMPT_CARD_NOTE_SELECTOR.to_owned())
        .gap(SECTION_PADDING / 2.)
        .child(
            div()
                .debug_selector(move || heading_selector)
                .text_size(SECONDARY_SIZE)
                .text_color(theme.muted_foreground)
                .child(heading),
        )
        .child(
            div()
                .debug_selector(move || text_selector)
                .text_size(SECONDARY_SIZE)
                .child(note.text.clone()),
        )
        .children(edited.map(|id| {
            super::prompt::action(
                PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR,
                "Edit character\u{2026}",
                None,
                ChipEvent::EditStoredCharacter(id.clone()),
                chips,
                cx,
            )
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use adamantine_core::author_note::AuthorNote;

    use super::{chip_label, placement};

    fn note(text: &str, depth: u32, at_top: bool) -> AuthorNote {
        AuthorNote {
            text: text.to_owned(),
            depth,
            at_top,
        }
    }

    #[test]
    fn a_note_lands_at_the_top_when_pinned_or_at_depth_0_and_at_its_depth_otherwise() {
        assert_eq!(placement(&note("x", 4, false)), "depth 4");
        assert_eq!(placement(&note("x", 0, false)), "top");
        assert_eq!(placement(&note("x", 4, true)), "top");
        assert_eq!(placement(&note("x", 999, false)), "depth 999");
    }

    #[test]
    fn the_chip_label_adds_the_notes_position_only_while_there_is_a_note() {
        assert_eq!(chip_label("Roleplay", &note("", 4, false)), "Roleplay");
        assert_eq!(chip_label("Roleplay", &note(" \n", 4, true)), "Roleplay");
        assert_eq!(
            chip_label("Roleplay", &note("Be brief.", 4, false)),
            "Roleplay \u{b7} note at depth 4"
        );
        assert_eq!(
            chip_label("Muse", &note("Be brief.", 4, true)),
            "Muse \u{b7} note at top"
        );
    }
}
