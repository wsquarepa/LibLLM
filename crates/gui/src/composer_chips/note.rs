//! The Prompt chip's author's note: the text and the depth the user edits in its menu, and
//! the card's own note shown beside them. Nothing is a draft: the text is stored when its
//! field loses focus or the menu closes, and the depth when it changes.

use adamantine_app::session_prompt::{
    CardNote, InvalidNoteDepth, MAX_NOTE_DEPTH, parse_note_depth,
};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Role, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};

use super::menu::{SECTION_PADDING, muted_line};
use super::{ChipEvent, ComposerChips, PendingNote};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};
use crate::theme::type_scale::SECONDARY_SIZE;

/// Names the note's text field.
pub const PROMPT_NOTE_SELECTOR: &str = "prompt-note";
pub const PROMPT_NOTE_EXPAND_SELECTOR: &str = "prompt-note-expand";
pub const PROMPT_DEPTH_SELECTOR: &str = "prompt-note-depth";
/// Names the inline error beside a depth outside the range.
pub const PROMPT_DEPTH_ERROR_SELECTOR: &str = "prompt-note-depth-error";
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

/// Where a note lands, as the chip says it: "top" for a note at depth 0, otherwise "depth N".
pub(super) fn placement(note: &AuthorNote) -> String {
    if note.depth == 0 {
        "top".to_owned()
    } else {
        format!("depth {}", note.depth)
    }
}

/// The Prompt chip's tooltip names the prompt and says where the note lands when the
/// session has one.
pub(super) fn chip_label(prompt_name: &str, note: &AuthorNote) -> String {
    if note.is_blank() {
        prompt_name.to_owned()
    } else {
        format!("{prompt_name}, note at {}", placement(note))
    }
}

/// What the user is editing while the Prompt menu is open.
pub(super) struct NoteEditor {
    /// The session the note belongs to: the one open when the menu opened.
    session_id: String,
    text: Entity<LongTextField>,
    depth: Entity<InputState>,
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

    /// The note the fields hold now. A depth that is not valid keeps the stored one.
    fn current(&self, cx: &App) -> AuthorNote {
        AuthorNote {
            text: self.text.read(cx).value(cx),
            depth: self.typed_depth(cx).unwrap_or(self.handed.depth),
        }
    }

    /// What the menu draws of the note.
    pub(super) fn section(&self, card_note: &CardNote, cx: &App) -> NoteSection {
        NoteSection {
            text: self.text.clone(),
            depth: self.depth.clone(),
            expanded: self.text.read(cx).is_expanded(),
            depth_error: self.typed_depth(cx).err(),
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
        self.forget_note(&session_id);
        self.pending_notes.push(PendingNote {
            session_id: session_id.clone(),
            note: note.clone(),
            failed: false,
        });
        Some((session_id, note))
    }

    /// [`Self::take_unstored_note`] for a window that closes, which also takes every note that could
    /// not be stored and whose menu is gone: no menu may open again to hand it over.
    pub(crate) fn take_notes_to_close(&mut self, cx: &App) -> Vec<(String, AuthorNote)> {
        let typed = self.take_unstored_note(cx);
        let failed = self
            .pending_notes
            .iter_mut()
            .filter_map(|pending| std::mem::take(&mut pending.failed).then_some(&*pending));
        failed
            .map(|pending| (pending.session_id.clone(), pending.note.clone()))
            .chain(typed)
            .collect()
    }

    /// Drops the note handed over for the session `session_id`, which a later one replaces or which
    /// goes with the session.
    pub(crate) fn forget_note(&mut self, session_id: &str) {
        self.pending_notes
            .retain(|pending| pending.session_id != session_id);
    }

    /// Takes in that `note`, handed over for the session `session_id`, was stored. The chip's
    /// listing of the open session does not show it yet, so that one goes with the next listing.
    pub(crate) fn note_stored(&mut self, session_id: &str, note: &AuthorNote) {
        let listed = self
            .prompt
            .loaded()
            .is_some_and(|prompt| prompt.session_id == session_id);
        if !listed {
            self.pending_notes
                .retain(|pending| pending.session_id != session_id || pending.note != *note);
        }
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
    /// next blur or close of a menu still editing it hands it over again. Returns whether it is
    /// still wanted: a later note of the session or the session's deletion takes its place.
    pub fn note_not_stored(&mut self, session_id: &str, note: &AuthorNote) -> bool {
        let pending = self
            .pending_notes
            .iter_mut()
            .find(|pending| pending.session_id == session_id && pending.note == *note);
        let is_wanted = pending.is_some();
        if let Some(pending) = pending {
            pending.failed = true;
        }
        if let Some(editor) = self.menu.as_mut().and_then(|menu| menu.note.as_mut())
            && editor.session_id == session_id
            && editor.handed == *note
        {
            editor.retry = true;
        }
        is_wanted
    }

    /// Reports the note the fields hold as [`ChipEvent::AuthorNote`] unless the owner was handed
    /// it already.
    pub(super) fn store_note(&mut self, cx: &mut Context<Self>) {
        if let Some((session_id, note)) = self.take_unstored_note(cx) {
            cx.emit(ChipEvent::AuthorNote { session_id, note });
        }
    }

    /// Whether the keyboard focus is in the open menu's note field.
    pub fn note_focused(&self, window: &Window, cx: &App) -> bool {
        self.menu
            .as_ref()
            .and_then(|menu| menu.note.as_ref())
            .is_some_and(|editor| editor.text_focus(cx).contains_focused(window, cx))
    }

    /// Whether the keyboard focus is in the open menu's note field or its depth field.
    pub(super) fn note_fields_focused(&self, window: &Window, cx: &App) -> bool {
        let depth_focused = self
            .menu
            .as_ref()
            .and_then(|menu| menu.note.as_ref())
            .is_some_and(|editor| {
                editor
                    .depth
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            });
        depth_focused || self.note_focused(window, cx)
    }

    /// The text the open menu's note field holds.
    pub fn note_text(&self, cx: &App) -> Option<String> {
        let editor = self.menu.as_ref()?.note.as_ref()?;
        Some(editor.text.read(cx).value(cx))
    }
}

/// The note section of the open menu as it is drawn.
#[derive(Clone)]
pub(super) struct NoteSection {
    text: Entity<LongTextField>,
    depth: Entity<InputState>,
    pub(super) expanded: bool,
    depth_error: Option<InvalidNoteDepth>,
    card_note: CardNote,
}

impl NoteSection {
    pub(super) fn text_field(&self) -> &Entity<LongTextField> {
        &self.text
    }

    /// The note's field, the depth, then the card's note or what stands in its place.
    /// The card's note offers to edit the card only where `offered_above`, the character the menu
    /// already offers to edit, is `None`.
    pub(super) fn drawn(
        &self,
        offered_above: Option<&CharacterId>,
        chips: &WeakEntity<ComposerChips>,
        cx: &App,
    ) -> Vec<AnyElement> {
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
                            .aria_label("Insert at depth"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(match self.depth_error.as_ref() {
                        Some(error) => div()
                            .id(PROMPT_DEPTH_ERROR_SELECTOR)
                            .debug_selector(|| PROMPT_DEPTH_ERROR_SELECTOR.to_owned())
                            .role(Role::Alert)
                            .aria_label(error.to_string())
                            .child(
                                muted_line(format!("0 to {MAX_NOTE_DEPTH}").into(), cx)
                                    .text_color(cx.theme().danger),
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
            Some(div().px(SECTION_PADDING).child(depth).into_any_element()),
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
    let heading = format!("Character's note at {}", placement(note));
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
            super::prompt::edit_character(PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR, id, chips)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use adamantine_core::author_note::AuthorNote;

    use super::{chip_label, placement};

    fn note(text: &str, depth: u32) -> AuthorNote {
        AuthorNote {
            text: text.to_owned(),
            depth,
        }
    }

    #[test]
    fn a_note_lands_at_the_top_at_depth_0_and_at_its_depth_otherwise() {
        assert_eq!(placement(&note("x", 4)), "depth 4");
        assert_eq!(placement(&note("x", 0)), "top");
        assert_eq!(placement(&note("x", 999)), "depth 999");
    }

    #[test]
    fn the_chip_label_adds_the_notes_position_only_while_there_is_a_note() {
        assert_eq!(chip_label("Roleplay", &note("", 4)), "Roleplay");
        assert_eq!(chip_label("Roleplay", &note(" \n", 0)), "Roleplay");
        assert_eq!(
            chip_label("Roleplay", &note("Be brief.", 4)),
            "Roleplay, note at depth 4"
        );
        assert_eq!(
            chip_label("Muse", &note("Be brief.", 0)),
            "Muse, note at top"
        );
    }
}
