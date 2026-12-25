//! The session's system prompt, the actions on each available prompt, and the author's note.
//! The menu also says when a character's card changes what the model reads.

use adamantine_app::session_prompt::{CardSlot, PromptChoices};
use adamantine_core::character::CharacterId;
use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};
use uuid::Uuid;

use super::menu::{
    Check, Footer, Menu, NewRow, Row, RowAction, SECTION_PADDING, divider, leave_for, muted_line,
};
use super::note::NoteSection;
use super::{ChipEvent, ComposerChips};
use crate::keyboard::CHIP_ROW_ACTION_CONTEXT;

pub const PROMPT_NEW_SELECTOR: &str = "prompt-new";
/// Names the line that says a card overrides or extends the system prompt.
pub const PROMPT_CARD_LINE_SELECTOR: &str = "prompt-card-line";
pub const PROMPT_EDIT_CHARACTER_SELECTOR: &str = "prompt-edit-character";
const EACH_SPEAKER_NOTE: &str = "Each speaker's card may override this";
const UNREADABLE_CARD_LINE: &str = "The character's card cannot be read, so it may change this";
const SECTION_GAP: Pixels = px(6.);

/// Names a system prompt's menu entry so headless tests can click it.
pub fn prompt_option_selector(id: Uuid) -> String {
    format!("prompt-option-{id}")
}

/// Names a system prompt's Edit action in the menu.
pub fn prompt_edit_selector(id: Uuid) -> String {
    format!("prompt-edit-{id}")
}

/// Names a system prompt's Duplicate action in the menu.
pub fn prompt_duplicate_selector(id: Uuid) -> String {
    format!("prompt-duplicate-{id}")
}

/// What a card does to the system prompt, as the chip's line says it, or `None` when the card
/// leaves the prompt as it is.
pub fn card_line(card: &CardSlot) -> Option<String> {
    match card {
        CardSlot::Linked => None,
        CardSlot::EachSpeaker => Some(EACH_SPEAKER_NOTE.to_owned()),
        CardSlot::Overridden { character, .. } => Some(format!("Overridden by {character}'s card")),
        CardSlot::Extended { character, .. } => Some(format!("Extended by {character}'s card")),
        CardSlot::Unreadable => Some(UNREADABLE_CARD_LINE.to_owned()),
    }
}

/// One row per prompt, in order, with the session's prompt checked. The prompts are few enough to
/// go without a filter.
pub(super) fn menu(choices: &PromptChoices, note: Option<NoteSection>) -> Menu {
    let row = |prompt: &SystemPrompt| Row {
        selector: prompt_option_selector(prompt.id),
        label: prompt.name.clone().into(),
        check: Check::when(prompt.id == choices.linked),
        pick: Some(ChipEvent::SystemPrompt(prompt.id)),
        edit: Some(RowAction {
            button: prompt_edit_selector(prompt.id),
            event: ChipEvent::EditSystemPrompt(prompt.id),
        }),
        duplicate: Some(RowAction {
            button: prompt_duplicate_selector(prompt.id),
            event: ChipEvent::DuplicateSystemPrompt(prompt.id),
        }),
        ..Row::default()
    };
    Menu {
        heading: "Prompt",
        filter: None,
        multi_select: false,
        rows: choices.prompts.iter().map(row).collect(),
        new: Some(NewRow {
            selector: PROMPT_NEW_SELECTOR,
            label: "New prompt\u{2026}",
            event: ChipEvent::NewSystemPrompt,
        }),
        footer: Footer::Prompt {
            card: choices.card.clone(),
            note,
        },
    }
}

pub(super) fn edit_character(
    selector: &'static str,
    id: &CharacterId,
    chips: &WeakEntity<ComposerChips>,
) -> AnyElement {
    let chips = chips.clone();
    let event = ChipEvent::EditStoredCharacter(id.clone());
    div()
        // The menu would take Enter on a focused button as choosing the highlighted row.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(|| selector.to_owned())
        .flex_shrink_0()
        .child(
            Button::new(selector)
                .ghost()
                .small()
                .label("Edit character\u{2026}")
                .on_click(move |_, window, cx| leave_for(&chips, event.clone(), window, cx)),
        )
        .into_any_element()
}

/// The card's effect on the prompt and the author's note, below the New row.
pub(super) fn footer(
    card: &CardSlot,
    note: Option<&NoteSection>,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let edited_character = match card {
        CardSlot::Overridden { id, .. } | CardSlot::Extended { id, .. } => Some(id),
        CardSlot::Linked | CardSlot::EachSpeaker | CardSlot::Unreadable => None,
    };
    let card_line = card_line(card).map(|line| {
        h_flex()
            .debug_selector(|| PROMPT_CARD_LINE_SELECTOR.to_owned())
            .px(SECTION_PADDING)
            .gap(SECTION_PADDING)
            .justify_between()
            .items_center()
            .child(muted_line(line.into(), cx).flex_1().min_w_0())
            .when_some(edited_character, |row, id| {
                row.child(edit_character(PROMPT_EDIT_CHARACTER_SELECTOR, id, chips))
            })
            .into_any_element()
    });
    let mut body = Vec::new();
    if let Some(line) = card_line {
        body.push(divider(cx).into_any_element());
        body.push(line);
    }
    if let Some(note) = note {
        body.push(divider(cx).into_any_element());
        body.extend(note.drawn(edited_character, chips, cx));
    }
    v_flex()
        .id("prompt-menu-body")
        .gap(SECTION_GAP)
        .overflow_y_scroll()
        .children(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use adamantine_app::session_prompt::CardSlot;
    use adamantine_core::character::CharacterId;
    use uuid::Uuid;

    use super::card_line;

    #[test]
    fn the_card_line_names_the_character_and_what_its_card_does() {
        let named = |character: &str| character.to_owned();
        let id = CharacterId::from_uuid(Uuid::nil());
        assert_eq!(card_line(&CardSlot::Linked), None);
        assert_eq!(
            card_line(&CardSlot::Overridden {
                id: id.clone(),
                character: named("Ada")
            })
            .as_deref(),
            Some("Overridden by Ada's card")
        );
        assert_eq!(
            card_line(&CardSlot::Extended {
                id,
                character: named("Ada")
            })
            .as_deref(),
            Some("Extended by Ada's card")
        );
        assert_eq!(
            card_line(&CardSlot::EachSpeaker).as_deref(),
            Some("Each speaker's card may override this")
        );
        assert_eq!(
            card_line(&CardSlot::Unreadable).as_deref(),
            Some("The character's card cannot be read, so it may change this")
        );
    }
}
