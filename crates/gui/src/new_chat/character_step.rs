//! Step 1: the character grid with its filter, and beside it the About text and first message of
//! the card at the cursor.

use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _, Image, Pixels, Size,
    Subscription, Window, div, prelude::*, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::{
    CARD_WIDTH, CHOOSE_A_CHARACTER, NewChatWizard, PICKER_GAP, PICKER_PADDING,
    WIZARD_FIRST_MESSAGE_SELECTOR, WizardEvent, detail_panel, filter_field, new_chat_card_selector,
    on_keyboard_focus, picker_grid_width, picker_note, section_label,
};
use crate::library::{
    CardFace, CardGrid, CardGridHost, CardKind, DetailText, GRID_RING, NO_DESCRIPTION,
    PictureRequest, matching_positions, render_card_grid,
};
use crate::portrait_card::{self, CardState, portrait_card};
use crate::theme::type_scale::SUPPORTING_SIZE;

const SEARCH_LABEL: &str = "Search characters";
const GROUPS_UNAVAILABLE: &str = "Group chats are not available yet";
const NOTHING_AT_CURSOR: &str = "Move to a character to see its details";

pub(super) struct CharacterStep {
    grid: CardGrid,
    filter: Entity<InputState>,
    detail_text: DetailText,
    /// The slug of the chosen character, which the filter can hide without dropping.
    chosen: Option<String>,
    _subscriptions: [Subscription; 2],
}

impl CharacterStep {
    pub(super) fn new(window: &mut Window, cx: &mut Context<NewChatWizard>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_LABEL));
        let filter_subscription = cx.subscribe(&filter, |wizard, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                wizard.refilter(cx);
            }
        });
        let grid = CardGrid::new(cx);
        let focus_subscription = on_keyboard_focus(grid.focus(), window, cx, |wizard, cx| {
            if wizard.character.grid.cursor().is_none() && !wizard.character.grid.is_empty() {
                wizard.set_card_cursor(Some(0), cx);
            }
        });
        Self {
            grid,
            filter,
            detail_text: DetailText::default(),
            chosen: None,
            _subscriptions: [filter_subscription, focus_subscription],
        }
    }

    pub(super) fn filter_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }
}

impl NewChatWizard {
    /// The accessible labels of the cards the grid lists, in order.
    pub fn card_labels(&self) -> Vec<String> {
        self.character.grid.labels(self.listed_cards())
    }

    /// The picture the character's card shows, once it has arrived.
    pub fn picture(&self, slug: &str) -> Option<&Arc<Image>> {
        self.character.grid.picture(CardKind::Character, slug)
    }

    /// The slug of the chosen character.
    pub fn chosen_character(&self) -> Option<&str> {
        self.character.chosen.as_deref()
    }

    pub(super) fn chosen_entry(&self) -> Option<&LibraryEntry> {
        let chosen = self.chosen_character()?;
        self.loaded()?
            .characters
            .iter()
            .find(|entry| entry.slug == chosen)
    }

    /// Why the character with `slug` cannot be read, if it cannot.
    fn card_problem(&self, slug: &str) -> Option<&str> {
        self.loaded()?
            .cards
            .iter()
            .find(|card| card.slug == slug)?
            .problem
            .as_deref()
    }

    pub(super) fn refilter(&mut self, cx: &mut Context<Self>) {
        self.set_card_cursor(None, cx);
        let kept = matching_positions(self.listed_cards(), &self.character.filter.read(cx).value());
        self.character.grid.list(kept);
        cx.notify();
    }

    /// Chooses the character, or drops it when it is the chosen one. A chat takes one
    /// character, so a second one is refused.
    fn toggle_character(&mut self, slug: String, cx: &mut Context<Self>) {
        self.note = None;
        match &self.character.chosen {
            Some(chosen) if *chosen == slug => self.character.chosen = None,
            Some(_) => self.note = Some(GROUPS_UNAVAILABLE.into()),
            None => match self.card_problem(&slug) {
                Some(problem) => {
                    self.note = Some(format!("This card cannot be read: {problem}").into());
                }
                None => self.character.chosen = Some(slug),
            },
        }
        cx.notify();
    }

    pub(super) fn ask_for_a_character(&mut self, cx: &mut Context<Self>) {
        self.note = Some(CHOOSE_A_CHARACTER.into());
        cx.notify();
    }

    pub(super) fn character_body(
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
                    .child(filter_field(&self.character.filter, SEARCH_LABEL, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .m(-GRID_RING)
                            .child(render_card_grid(
                                self,
                                CardKind::Character,
                                picker_grid_width(width),
                                false,
                                cx,
                            )),
                    )
                    .children(picker_note(self.note.clone(), cx)),
            )
            .child(self.side_panel(window, cx))
    }

    fn side_panel(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let Some(entry) = self.cursor_card() else {
            return detail_panel::panel(
                "new-chat-detail-scroll".into(),
                vec![detail_panel::hint(NOTHING_AT_CURSOR, cx).into_any_element()],
                cx,
            );
        };
        let picture = self.picture(&entry.slug).cloned();
        let text = &self.character.detail_text;
        let mut contents = vec![
            detail_panel::identity(&entry.name, picture.clone(), Vec::new()).into_any_element(),
        ];
        contents.extend(self.card_problem(&entry.slug).map(|problem| {
            div()
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().danger)
                .child(format!("This card cannot be read: {problem}"))
                .into_any_element()
        }));
        contents.push(section_label("DESCRIPTION", cx).into_any_element());
        contents.push(
            detail_panel::body_text(text.about.as_ref(), NO_DESCRIPTION, window, cx)
                .into_any_element(),
        );
        if let Some(message) = &text.first_message {
            contents.push(detail_panel::divider(cx).into_any_element());
            contents.push(section_label("FIRST MESSAGE", cx).into_any_element());
            contents.push(
                detail_panel::first_message(&entry.name, picture, message, window, cx)
                    .debug_selector(|| WIZARD_FIRST_MESSAGE_SELECTOR.to_owned())
                    .into_any_element(),
            );
        }
        // Without its own id every character would share one scroll position.
        detail_panel::panel(
            format!("new-chat-detail-scroll-{}", entry.slug).into(),
            contents,
            cx,
        )
    }
}

impl CardGridHost for NewChatWizard {
    fn card_grid(&self) -> &CardGrid {
        &self.character.grid
    }

    fn card_grid_mut(&mut self) -> &mut CardGrid {
        &mut self.character.grid
    }

    fn stored_cards(&self) -> Option<Result<&[LibraryEntry], &str>> {
        Some(match self.offer.as_ref()? {
            Ok(offer) => Ok(offer.characters.as_slice()),
            Err(error) => Err(error.as_str()),
        })
    }

    fn card_element_selector(&self, _: CardKind, slug: &str) -> String {
        new_chat_card_selector(slug)
    }

    fn card_mark(&self, slug: &str) -> Option<bool> {
        Some(self.chosen_character() == Some(slug))
    }

    fn card_size(&self, _: Pixels) -> Size<Pixels> {
        size(CARD_WIDTH, portrait_card::MAX_HEIGHT)
    }

    fn card_tile(&self, face: CardFace<'_>, cx: &App) -> Div {
        let state = if self.chosen_character() == Some(face.entry.slug.as_str()) {
            CardState::Picked
        } else if face.at_cursor {
            CardState::Selected
        } else {
            CardState::Rest
        };
        portrait_card(&face.entry.name, face.picture, face.width, state, cx)
    }

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        let left = self.cursor_card().map(|entry| entry.slug.clone());
        self.character.grid.place_cursor(cursor);
        if self.cursor_card().map(|entry| entry.slug.as_str()) != left.as_deref() {
            let text = DetailText::of(self.cursor_card(), cx);
            self.character.detail_text = text;
        }
        cx.notify();
    }

    fn open_card(&mut self, position: usize, _: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slug) = self
            .character
            .grid
            .entry(self.listed_cards(), position)
            .map(|entry| entry.slug.clone())
        else {
            return;
        };
        self.set_card_cursor(Some(position), cx);
        window.focus(self.character.grid.focus(), cx);
        self.toggle_character(slug, cx);
    }

    fn load_card_pictures(&mut self, requests: Vec<PictureRequest>, cx: &mut Context<Self>) {
        cx.emit(WizardEvent::LoadPictures(requests));
    }
}
