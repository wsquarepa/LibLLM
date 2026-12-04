//! Step 2: the personas as a single-choice grid of cards with its filter, the config's default
//! preselected, and beside it the persona at the cursor, or without one the picked persona, or
//! without a pick the first listed one.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{LibraryEntry, PersonaEntry};
use adamantine_core::persona::PersonaId;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Image, Pixels, Role,
    ScrollHandle, SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::{
    CARD_WIDTH, DETAIL_IDENTITY, NewChatWizard, PICKER_GAP, PICKER_PADDING, filter_field,
    new_chat_persona_selector, on_keyboard_focus, picker_grid_width, picker_note, side_panel,
};
use crate::detail_panel::{self, section_label};
use crate::keyboard::{CARD_GRID_CONTEXT, PickCard};
use crate::library::{
    CardMove, CursorDown, CursorLeft, CursorRight, CursorUp, DetailText, GRID_CARD_GAP, GRID_RING,
    NO_DESCRIPTION, OpenCard, column_count, moved, name_matches,
};
use crate::portrait_card::{self, CardState, portrait_card};
use crate::theme;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_SIZE};

pub(super) const WITHOUT_LABEL: &str = "No persona";
const WITHOUT_DESCRIPTION: &str = "The session starts without a persona.";
const SEARCH_LABEL: &str = "Search personas";
const GRID_LABEL: &str = "Personas";
const NO_MATCHES: &str = "No matches";
const NOTHING_LISTED: &str = "No persona to show";

/// The persona chosen for the new chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonaPick {
    /// Nothing yet: the personas are still being read, or the default one cannot be used.
    Undecided,
    /// The chat has no persona.
    Without,
    Persona(PersonaId),
}

/// What to say when the config's `default_persona` names no stored persona.
pub(crate) fn missing_default_persona(default: &PersonaId) -> String {
    format!(
        "default_persona \"{default}\" in config.toml names no stored persona; \
         import it or change the setting"
    )
}

/// What the step starts on: the default persona, or none without a default. A default that is
/// missing or unreadable leaves the choice open and says why.
fn preselected(
    default: Option<&PersonaId>,
    personas: &[PersonaEntry],
) -> (PersonaPick, Option<String>) {
    let Some(default) = default else {
        return (PersonaPick::Without, None);
    };
    match personas.iter().find(|persona| persona.id == *default) {
        None => (
            PersonaPick::Undecided,
            Some(missing_default_persona(default)),
        ),
        Some(PersonaEntry {
            name,
            problem: Some(problem),
            ..
        }) => (
            PersonaPick::Undecided,
            Some(format!(
                "The default persona \"{name}\" cannot be read: {problem}"
            )),
        ),
        Some(_) => (PersonaPick::Persona(default.clone()), None),
    }
}

/// A card of the grid. Cards are plain elements, not a virtual list, so every stored persona is
/// laid out; switch to the [`CardGrid`](crate::library::CardGrid) if that ever measures slow.
struct PersonaCard<'a> {
    pick: PersonaPick,
    id: Option<&'a PersonaId>,
    name: &'a str,
    problem: Option<&'a str>,
    default: bool,
}

impl<'a> PersonaCard<'a> {
    fn label(&self) -> String {
        let mut label = self.name.to_owned();
        if self.default {
            label.push_str(", default");
        }
        if self.problem.is_some() {
            label.push_str(", unreadable");
        }
        label
    }

    /// The choice picking the card makes, or why it cannot be made.
    fn choice(&self) -> Result<PersonaPick, UnreadablePersona<'a>> {
        match self.problem {
            Some(problem) => Err(UnreadablePersona { problem }),
            None => Ok(self.pick.clone()),
        }
    }
}

/// Why a persona card cannot be picked: the persona cannot be read, for the reason the Library
/// gave.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("This persona cannot be read: {problem}")]
struct UnreadablePersona<'a> {
    problem: &'a str,
}

/// "No persona" and then each stored persona.
fn persona_cards<'a>(
    default: Option<&PersonaId>,
    personas: &'a [PersonaEntry],
) -> Vec<PersonaCard<'a>> {
    let without = PersonaCard {
        pick: PersonaPick::Without,
        id: None,
        name: WITHOUT_LABEL,
        problem: None,
        default: false,
    };
    let stored = personas.iter().map(|persona| PersonaCard {
        pick: PersonaPick::Persona(persona.id.clone()),
        id: Some(&persona.id),
        name: &persona.name,
        problem: persona.problem.as_deref(),
        default: default == Some(&persona.id),
    });
    std::iter::once(without).chain(stored).collect()
}

pub(super) struct PersonaStep {
    default: Option<PersonaId>,
    pick: PersonaPick,
    /// Why the default persona is not preselected, until another choice is made.
    problem: Option<SharedString>,
    pictures: HashMap<PersonaId, Arc<Image>>,
    filter: Entity<InputState>,
    /// The cursor's position among the listed cards.
    cursor: Option<usize>,
    /// The persona whose description `detail_text` holds.
    described: Option<PersonaId>,
    detail_text: DetailText,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl PersonaStep {
    pub(super) fn new(
        default: Option<PersonaId>,
        window: &mut Window,
        cx: &mut Context<NewChatWizard>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_LABEL));
        let filter_subscription = cx.subscribe(&filter, |wizard, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                wizard.persona.scroll.set_offset(gpui::Point::default());
                wizard.set_persona_cursor(None, cx);
            }
        });
        let focus = cx.focus_handle();
        let focus_subscription =
            on_keyboard_focus(&focus, window, cx, NewChatWizard::place_persona_cursor);
        Self {
            default,
            pick: PersonaPick::Undecided,
            problem: None,
            pictures: HashMap::new(),
            filter,
            cursor: None,
            described: None,
            detail_text: DetailText::default(),
            focus,
            scroll: ScrollHandle::new(),
            _subscriptions: [filter_subscription, focus_subscription],
        }
    }

    pub(super) fn load(
        &mut self,
        personas: &[PersonaEntry],
        pictures: HashMap<PersonaId, Arc<Image>>,
    ) {
        let (pick, problem) = preselected(self.default.as_ref(), personas);
        self.pick = pick;
        self.problem = problem.map(Into::into);
        self.pictures = pictures;
    }

    pub(super) fn detail_text(&self) -> &DetailText {
        &self.detail_text
    }

    pub(super) fn filter_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    pub(super) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// The name of the chosen persona, or `None` without one.
    pub(super) fn chosen_name<'a>(&self, personas: &'a [PersonaEntry]) -> Option<&'a str> {
        let PersonaPick::Persona(chosen) = &self.pick else {
            return None;
        };
        personas
            .iter()
            .find(|persona| persona.id == *chosen)
            .map(|persona| persona.name.as_str())
    }

    fn choose(&mut self, pick: PersonaPick) {
        self.pick = pick;
        self.problem = None;
    }
}

impl NewChatWizard {
    pub fn persona(&self) -> &PersonaPick {
        &self.persona.pick
    }

    /// The picture the persona's card shows. A persona without one draws a monogram.
    pub fn persona_picture(&self, id: &PersonaId) -> Option<&Arc<Image>> {
        self.persona.pictures.get(id)
    }

    /// The accessible labels of the persona cards the filter keeps, in order.
    pub fn persona_labels(&self, cx: &App) -> Vec<String> {
        self.listed_personas(cx)
            .iter()
            .map(PersonaCard::label)
            .collect()
    }

    fn listed_personas(&self, cx: &App) -> Vec<PersonaCard<'_>> {
        let query = self.persona.filter.read(cx).value();
        let mut listed = persona_cards(self.persona.default.as_ref(), self.personas());
        listed.retain(|entry| name_matches(entry.name, &query));
        listed
    }

    /// The card the detail panel describes: the one at the cursor, or without a cursor the
    /// picked one, or without a pick the first listed one.
    fn described_persona(&self, cx: &App) -> Option<PersonaCard<'_>> {
        match self.persona.cursor {
            Some(cursor) => self.listed_personas(cx).into_iter().nth(cursor),
            None => persona_cards(self.persona.default.as_ref(), self.personas())
                .into_iter()
                .find(|entry| entry.pick == self.persona.pick)
                .or_else(|| self.listed_personas(cx).into_iter().next()),
        }
    }

    /// The stored fields of the persona the detail panel describes.
    pub(super) fn described_persona_entry(&self) -> Option<&LibraryEntry<PersonaId>> {
        let described = self.persona.described.as_ref()?;
        self.loaded()?
            .persona_entries
            .iter()
            .find(|entry| entry.id == *described)
    }

    /// Parses the description of the persona the panel now shows, if it shows another one.
    pub(super) fn describe_persona(&mut self, cx: &mut Context<Self>) {
        let described = self
            .described_persona(cx)
            .and_then(|entry| entry.id.cloned());
        if described != self.persona.described {
            self.persona.described = described;
            let text = DetailText::of(self.described_persona_entry(), cx);
            self.persona.detail_text = text;
        }
        cx.notify();
    }

    fn set_persona_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        self.persona.cursor = cursor;
        self.describe_persona(cx);
    }

    /// Puts the cursor on the picked card, or on the first, when the grid has none.
    fn place_persona_cursor(&mut self, cx: &mut Context<Self>) {
        if self.persona.cursor.is_some() {
            return;
        }
        let listed = self.listed_personas(cx);
        let picked = listed
            .iter()
            .position(|entry| entry.pick == self.persona.pick);
        let cursor = picked.or((!listed.is_empty()).then_some(0));
        self.set_persona_cursor(cursor, cx);
    }

    fn move_persona(&mut self, movement: CardMove, columns: usize, cx: &mut Context<Self>) {
        let count = self.listed_personas(cx).len();
        let Some(position) = moved(self.persona.cursor, movement, count, columns) else {
            return;
        };
        self.persona.scroll.scroll_to_item(position / columns);
        self.set_persona_cursor(Some(position), cx);
    }

    /// Picks the card at `position` among the listed ones.
    fn pick_persona(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.listed_personas(cx).get(position).map(|card| {
            card.choice()
                .map_err(|refusal| SharedString::from(refusal.to_string()))
        }) else {
            return;
        };
        self.note = None;
        match choice {
            Ok(pick) => self.persona.choose(pick),
            Err(refusal) => self.note = Some(refusal),
        }
        window.focus(&self.persona.focus, cx);
        self.set_persona_cursor(Some(position), cx);
    }

    pub(super) fn persona_body(
        &self,
        width: Pixels,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        h_flex()
            .size_full()
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(PICKER_PADDING)
                    .gap(PICKER_GAP)
                    .child(filter_field(&self.persona.filter, SEARCH_LABEL, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .m(-GRID_RING)
                            .child(self.persona_grid(picker_grid_width(width), cx)),
                    )
                    .children(picker_note(self.note.clone(), cx)),
            )
            .child(self.persona_panel(window, cx))
    }

    fn persona_grid(&self, width: Pixels, cx: &Context<Self>) -> impl IntoElement + use<> {
        let listed = self.listed_personas(cx);
        let count = listed.len();
        let columns = column_count(width - GRID_RING * 2., CARD_WIDTH);
        let mut cards = listed
            .into_iter()
            .enumerate()
            .map(|(position, entry)| self.persona_card(position, entry, cx));
        let rows: Vec<_> = (0..count.div_ceil(columns))
            .map(|row| {
                h_flex()
                    .id(("new-chat-persona-row", row))
                    .role(Role::Row)
                    .flex_shrink_0()
                    .items_start()
                    .gap(GRID_CARD_GAP)
                    .h(portrait_card::MAX_HEIGHT)
                    .children(cards.by_ref().take(columns))
            })
            .collect();
        v_flex()
            .id("new-chat-personas")
            .key_context(CARD_GRID_CONTEXT)
            .track_focus(&self.persona.focus.clone().tab_stop(count > 0))
            .role(Role::Grid)
            .aria_label(GRID_LABEL)
            .aria_column_count(columns)
            .aria_row_count(rows.len())
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.persona.scroll)
            .gap(GRID_CARD_GAP)
            .rounded(cx.theme().radius)
            .map(|grid| theme::focus_ring(grid, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(move |wizard, _: &CursorLeft, _, cx| {
                wizard.move_persona(CardMove::Left, columns, cx);
            }))
            .on_action(cx.listener(move |wizard, _: &CursorRight, _, cx| {
                wizard.move_persona(CardMove::Right, columns, cx);
            }))
            .on_action(cx.listener(move |wizard, _: &CursorUp, _, cx| {
                wizard.move_persona(CardMove::Up, columns, cx);
            }))
            .on_action(cx.listener(move |wizard, _: &CursorDown, _, cx| {
                wizard.move_persona(CardMove::Down, columns, cx);
            }))
            .on_action(cx.listener(|wizard, _: &OpenCard, window, cx| {
                wizard.pick_persona(wizard.persona.cursor.unwrap_or(0), window, cx);
            }))
            .on_action(cx.listener(move |wizard, _: &PickCard, window, cx| {
                if let Some(position) = wizard.persona.cursor {
                    wizard.pick_persona(position, window, cx);
                } else {
                    wizard.move_persona(CardMove::Down, columns, cx);
                }
            }))
            .when(count == 0, |grid| {
                grid.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(NO_MATCHES),
                )
            })
            .children(rows)
    }

    fn persona_card(
        &self,
        position: usize,
        entry: PersonaCard<'_>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let selector = new_chat_persona_selector(entry.id);
        let label = entry.label();
        let picked = entry.pick == self.persona.pick;
        let state = if picked {
            CardState::Picked
        } else if self.persona.cursor == Some(position) {
            CardState::Selected
        } else {
            CardState::Rest
        };
        let picture = entry
            .id
            .and_then(|id| self.persona.pictures.get(id).cloned());
        portrait_card(entry.name, picture, CARD_WIDTH, state, cx)
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::GridCell)
            .aria_label(label)
            .aria_selected(picked)
            .on_click(cx.listener(move |wizard, _, window, cx| {
                wizard.pick_persona(position, window, cx);
            }))
    }

    fn persona_panel(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let Some(entry) = self.described_persona(cx) else {
            return side_panel(
                "new-chat-persona-detail-scroll".into(),
                vec![detail_panel::hint(NOTHING_LISTED, cx).into_any_element()],
                cx,
            );
        };
        let picture = entry
            .id
            .and_then(|id| self.persona.pictures.get(id).cloned());
        let default_mark = entry.default.then(|| {
            div()
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child("Default")
                .into_any_element()
        });
        let mut contents = vec![
            detail_panel::identity(
                DETAIL_IDENTITY,
                entry.name,
                picture,
                default_mark.into_iter().collect(),
            )
            .into_any_element(),
        ];
        contents.extend(entry.problem.map(|problem| {
            div()
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().danger)
                .child(format!("This persona cannot be read: {problem}"))
                .into_any_element()
        }));
        let missing = match entry.id {
            Some(_) => NO_DESCRIPTION,
            None => WITHOUT_DESCRIPTION,
        };
        contents.push(section_label("PERSONA", cx).into_any_element());
        contents.push(
            detail_panel::body_text(
                self.persona.detail_text.about.as_ref(),
                missing,
                &self.code_copy(cx),
                window,
                cx,
            )
            .into_any_element(),
        );
        side_panel(
            format!(
                "new-chat-persona-detail-scroll-{}",
                entry.id.map(PersonaId::to_string).unwrap_or_default()
            )
            .into(),
            contents,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::characters::PersonaEntry;
    use adamantine_core::persona::PersonaId;

    use super::{PersonaPick, persona_cards, preselected};

    fn persona(name: &str, problem: Option<&str>) -> PersonaEntry {
        PersonaEntry {
            id: PersonaId::generate(),
            name: name.to_owned(),
            problem: problem.map(str::to_owned),
        }
    }

    #[test]
    fn only_a_readable_default_is_preselected_and_any_other_default_says_why() {
        let personas = [persona("Ada", None), persona("Bob", Some("bad text"))];
        let [ada, bob] = [&personas[0].id, &personas[1].id];

        assert_eq!(preselected(None, &personas), (PersonaPick::Without, None));
        assert_eq!(
            preselected(Some(ada), &personas),
            (PersonaPick::Persona(ada.clone()), None)
        );
        let (pick, problem) = preselected(Some(bob), &personas);
        assert_eq!(pick, PersonaPick::Undecided);
        assert_eq!(
            problem.as_deref(),
            Some("The default persona \"Bob\" cannot be read: bad text")
        );
        let ghost = PersonaId::generate();
        let (pick, problem) = preselected(Some(&ghost), &personas);
        assert_eq!(pick, PersonaPick::Undecided);
        assert!(problem.is_some_and(|problem| problem.contains(&ghost.to_string())));
    }

    #[test]
    fn picking_a_card_that_cannot_be_read_is_refused_with_the_reason() {
        let personas = [persona("Ada", Some("bad text")), persona("Bob", None)];

        let choices: Vec<_> = persona_cards(None, &personas)
            .iter()
            .map(super::PersonaCard::choice)
            .collect();

        assert_eq!(
            choices,
            [
                Ok(PersonaPick::Without),
                Err(super::UnreadablePersona {
                    problem: "bad text"
                }),
                Ok(PersonaPick::Persona(personas[1].id.clone())),
            ]
        );
    }
}
