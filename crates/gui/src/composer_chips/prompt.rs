//! The Prompt chip's menu: the session's system prompt as a select, the Edit, Duplicate and New
//! actions on it, the line that says when the character's card changes what the model reads,
//! the author's note, and the note that a change applies from the next turn.

use adamantine_app::session_prompt::{CardSlot, PromptChoices};
use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;
use uuid::Uuid;

use super::menu::{ICON_SIZE, MenuRow, RowInfo};
use super::note::NoteSection;
use super::{ChipEvent, ComposerChips, row_text};
use crate::keyboard::CHIP_ROW_ACTION_CONTEXT;
use crate::theme::type_scale::SECONDARY_SIZE;

pub const PROMPT_EDIT_SELECTOR: &str = "prompt-edit";
pub const PROMPT_DUPLICATE_SELECTOR: &str = "prompt-duplicate";
pub const PROMPT_NEW_SELECTOR: &str = "prompt-new";
/// Names the line that says a card overrides or extends the system prompt.
pub const PROMPT_CARD_LINE_SELECTOR: &str = "prompt-card-line";
pub const PROMPT_EDIT_CHARACTER_SELECTOR: &str = "prompt-edit-character";
/// Names the note that a change applies from the next turn.
pub const PROMPT_FOOTER_SELECTOR: &str = "prompt-footer";

const NEXT_TURN_NOTE: &str = "Changes apply from the next turn.";
const EACH_SPEAKER_NOTE: &str = "Each speaker's card may override this";
const DIVIDER_HEIGHT: Pixels = px(1.);
const SECTION_PADDING: Pixels = px(8.);
const ACTIONS_GAP: Pixels = px(4.);
const SECTION_GAP: Pixels = px(6.);

/// Names a system prompt's menu entry so headless tests can click it.
pub fn prompt_option_selector(id: Uuid) -> String {
    format!("prompt-option-{id}")
}

/// What a card does to the system prompt, as the chip's line says it, or `None` when the card
/// leaves the prompt as it is.
pub fn card_line(card: &CardSlot) -> Option<String> {
    match card {
        CardSlot::Linked => None,
        CardSlot::EachSpeaker => Some(EACH_SPEAKER_NOTE.to_owned()),
        CardSlot::Overridden { character } => Some(format!("Overridden by {character}'s card")),
        CardSlot::Extended { character } => Some(format!("Extended by {character}'s card")),
    }
}

pub(super) fn info(prompt: &SystemPrompt) -> RowInfo {
    RowInfo {
        label: prompt.name.clone().into(),
        pickable: true,
    }
}

/// One row per prompt, in order, with the session's prompt checked.
pub(super) fn rows(choices: &PromptChoices, cx: &App) -> Vec<MenuRow> {
    choices
        .prompts
        .iter()
        .map(|prompt| MenuRow {
            info: info(prompt),
            checked: prompt.id == choices.linked,
            selector: prompt_option_selector(prompt.id),
            content: vec![row_text(prompt.name.clone().into(), None, cx).into_any_element()],
        })
        .collect()
}

fn manage(chips: &WeakEntity<ComposerChips>, event: ChipEvent, window: &mut Window, cx: &mut App) {
    chips
        .update(cx, |chips, cx| chips.leave_menu_for(event, window, cx))
        .ok();
}

pub(super) fn action(
    selector: &'static str,
    label: &'static str,
    icon: Option<Icon>,
    event: ChipEvent,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> AnyElement {
    let chips = chips.clone();
    div()
        // The menu would take Enter on a focused button as choosing the highlighted row.
        .key_context(CHIP_ROW_ACTION_CONTEXT)
        .debug_selector(|| selector.to_owned())
        .flex_shrink_0()
        .child(
            Button::new(selector)
                .ghost()
                .small()
                .accessibility_label(label)
                .child(
                    h_flex()
                        .gap(ACTIONS_GAP)
                        .when_some(icon, |face, icon| {
                            face.child(icon.size(ICON_SIZE).text_color(cx.theme().foreground))
                        })
                        .child(label),
                )
                .on_click(move |_, window, cx| manage(&chips, event.clone(), window, cx)),
        )
        .into_any_element()
}

/// What follows the prompt rows, top to bottom: a divider, the actions on the linked prompt, the
/// card line when the card changes the slot, the author's note, and the next-turn note. A menu
/// taller than the room it has scrolls this part, while a menu with the note expanded shows the
/// note's field alone.
pub(super) fn below_rows(
    choices: &PromptChoices,
    note: Option<&NoteSection>,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> Vec<AnyElement> {
    if let Some(note) = note.filter(|note| note.expanded) {
        return vec![
            div()
                .px(SECTION_PADDING)
                .child(note.text_field().clone())
                .into_any_element(),
        ];
    }
    let theme = cx.theme();
    let divider = div()
        .h(DIVIDER_HEIGHT)
        .flex_shrink_0()
        .bg(theme.border)
        .into_any_element();
    let actions = h_flex()
        .px(SECTION_PADDING)
        .gap(ACTIONS_GAP)
        .child(action(
            PROMPT_EDIT_SELECTOR,
            "Edit",
            Some(Icon::new(ExtraIcon::Pencil)),
            ChipEvent::EditSystemPrompt(choices.linked),
            chips,
            cx,
        ))
        .child(action(
            PROMPT_DUPLICATE_SELECTOR,
            "Duplicate",
            Some(Icon::new(IconName::Copy)),
            ChipEvent::DuplicateSystemPrompt(choices.linked),
            chips,
            cx,
        ))
        .child(action(
            PROMPT_NEW_SELECTOR,
            "New prompt\u{2026}",
            Some(Icon::new(IconName::Plus)),
            ChipEvent::NewSystemPrompt,
            chips,
            cx,
        ))
        .into_any_element();
    let muted = |text: SharedString| {
        let selector = text.to_string();
        div()
            .debug_selector(move || selector)
            .text_size(SECONDARY_SIZE)
            .text_color(theme.muted_foreground)
            .child(text)
    };
    let card = card_line(&choices.card).map(|line| {
        let edits_character = matches!(
            choices.card,
            CardSlot::Overridden { .. } | CardSlot::Extended { .. }
        );
        h_flex()
            .debug_selector(|| PROMPT_CARD_LINE_SELECTOR.to_owned())
            .px(SECTION_PADDING)
            .gap(SECTION_PADDING)
            .justify_between()
            .items_center()
            .child(muted(line.into()).flex_1().min_w_0())
            .when(edits_character, |row| {
                row.child(action(
                    PROMPT_EDIT_CHARACTER_SELECTOR,
                    "Edit character\u{2026}",
                    None,
                    ChipEvent::EditCharacter,
                    chips,
                    cx,
                ))
            })
            .into_any_element()
    });
    let footer = div()
        .debug_selector(|| PROMPT_FOOTER_SELECTOR.to_owned())
        .child(muted(NEXT_TURN_NOTE.into()))
        .px(SECTION_PADDING)
        .pb(SECTION_PADDING)
        .into_any_element();
    let mut body = vec![divider, actions];
    body.extend(card);
    if let Some(note) = note {
        body.push(
            div()
                .h(DIVIDER_HEIGHT)
                .flex_shrink_0()
                .bg(theme.border)
                .into_any_element(),
        );
        body.extend(note.drawn(chips, cx));
    }
    body.push(footer);
    vec![
        v_flex()
            .id("prompt-menu-body")
            .gap(SECTION_GAP)
            .overflow_y_scroll()
            .children(body)
            .into_any_element(),
    ]
}

impl ComposerChips {
    /// The prompt in row `row` of the menu.
    pub(super) fn prompt_at(&self, row: usize) -> Option<Uuid> {
        Some(self.prompt.as_ref()?.prompts.get(row)?.id)
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::session_prompt::CardSlot;

    use super::card_line;

    #[test]
    fn the_card_line_names_the_character_and_what_its_card_does() {
        let named = |character: &str| character.to_owned();
        assert_eq!(card_line(&CardSlot::Linked), None);
        assert_eq!(
            card_line(&CardSlot::Overridden {
                character: named("Ada")
            })
            .as_deref(),
            Some("Overridden by Ada's card")
        );
        assert_eq!(
            card_line(&CardSlot::Extended {
                character: named("Ada")
            })
            .as_deref(),
            Some("Extended by Ada's card")
        );
        assert_eq!(
            card_line(&CardSlot::EachSpeaker).as_deref(),
            Some("Each speaker's card may override this")
        );
    }
}
