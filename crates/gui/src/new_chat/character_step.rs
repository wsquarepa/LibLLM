//! Step 1: the character grid with its filter, and beside it the About text and first message of
//! the card at the cursor, or without one the first listed card.

use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use adamantine_core::character::CharacterId;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Image, Pixels,
    Subscription, Window, div, prelude::*,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::{
    CARD_WIDTH, DETAIL_IDENTITY, NewChatWizard, PICKER_GAP, PICKER_PADDING,
    WIZARD_FIRST_MESSAGE_SELECTOR, WizardEvent, filter_field, new_chat_card_selector,
    on_keyboard_focus, picker_grid_width, picker_note, side_panel,
};
use crate::detail_panel::{self, section_label};
use crate::library::{
    CardGrid, CardGridHost, CardKind, DetailText, GRID_RING, Layout, NO_DESCRIPTION,
    PictureRequest, matching_positions, render_card_grid,
};
use crate::portrait::PortraitId;
use crate::portrait_card::CardState;
use crate::theme::type_scale::SUPPORTING_SIZE;

const SEARCH_LABEL: &str = "Search characters";
const GROUPS_UNAVAILABLE: &str = "Group chats are not available yet";
const NOTHING_LISTED: &str = "No character to show";

pub(super) struct CharacterStep {
    grid: CardGrid,
    filter: Entity<InputState>,
    /// The character whose texts `detail_text` holds.
    described: Option<CharacterId>,
    detail_text: DetailText,
    /// The chosen character, which the filter can hide without dropping.
    chosen: Option<CharacterId>,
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
            described: None,
            detail_text: DetailText::default(),
            chosen: None,
            _subscriptions: [filter_subscription, focus_subscription],
        }
    }

    pub(super) fn detail_text(&self) -> &DetailText {
        &self.detail_text
    }

    pub(super) fn filter_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }
}

impl NewChatWizard {
    /// The accessible labels of the cards the grid lists, in order.
    pub fn card_labels(&self) -> Vec<String> {
        self.character.grid.labels(self.all_cards())
    }

    /// The picture the character's card shows, once it has arrived.
    pub fn picture(&self, id: &CharacterId) -> Option<&Arc<Image>> {
        self.character
            .grid
            .picture(&PortraitId::Character(id.clone()))
    }

    /// The chosen character.
    pub fn chosen_character(&self) -> Option<&CharacterId> {
        self.character.chosen.as_ref()
    }

    pub(super) fn chosen_entry(&self) -> Option<&LibraryEntry<CharacterId>> {
        let chosen = self.chosen_character()?;
        self.loaded()?
            .characters
            .iter()
            .find(|entry| entry.id == *chosen)
    }

    /// Why the character `id` cannot be read, if it cannot.
    fn card_problem(&self, id: &CharacterId) -> Option<&str> {
        self.loaded()?
            .cards
            .iter()
            .find(|card| card.id == *id)?
            .problem
            .as_deref()
    }

    pub(super) fn refilter(&mut self, cx: &mut Context<Self>) {
        self.character.grid.place_cursor(None);
        let kept = matching_positions(self.all_cards(), &self.character.filter.read(cx).value());
        self.character.grid.list(kept);
        self.describe_character(cx);
    }

    /// The card the detail panel describes: the one at the cursor, or without a cursor the first
    /// listed one.
    pub(super) fn described_character(&self) -> Option<&LibraryEntry<CharacterId>> {
        self.cursor_card()
            .or_else(|| self.character.grid.entry(self.all_cards(), 0))
    }

    /// Parses the texts of the character the panel now shows, if it shows another one.
    fn describe_character(&mut self, cx: &mut Context<Self>) {
        let described = self.described_character().map(|entry| entry.id.clone());
        if described != self.character.described {
            self.character.described = described;
            let text = DetailText::of(self.described_character(), cx);
            self.character.detail_text = text;
        }
        cx.notify();
    }

    /// Chooses the character, or drops it when it is the chosen one. A chat takes one
    /// character, so a second one is refused.
    fn toggle_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        self.note = None;
        match &self.character.chosen {
            Some(chosen) if *chosen == id => self.character.chosen = None,
            Some(_) => self.note = Some(GROUPS_UNAVAILABLE.into()),
            None => match self.card_problem(&id) {
                Some(problem) => {
                    self.note = Some(format!("This card cannot be read: {problem}").into());
                }
                None => self.character.chosen = Some(id),
            },
        }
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
                                Layout::Wide,
                                cx,
                            )),
                    )
                    .children(picker_note(self.note.clone(), cx)),
            )
            .child(self.side_panel(window, cx))
    }

    fn side_panel(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let Some(entry) = self.described_character() else {
            return side_panel(
                "new-chat-detail-scroll".into(),
                vec![detail_panel::hint(NOTHING_LISTED, cx).into_any_element()],
                cx,
            );
        };
        let picture = self.picture(&entry.id).cloned();
        let text = &self.character.detail_text;
        let code_copy = self.code_copy(cx);
        let mut contents = vec![
            detail_panel::identity(DETAIL_IDENTITY, &entry.name, picture.clone(), Vec::new())
                .into_any_element(),
        ];
        contents.extend(self.card_problem(&entry.id).map(|problem| {
            div()
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().danger)
                .child(format!("This card cannot be read: {problem}"))
                .into_any_element()
        }));
        contents.push(section_label("DESCRIPTION", cx).into_any_element());
        contents.push(
            detail_panel::body_text(text.about.as_ref(), NO_DESCRIPTION, &code_copy, window, cx)
                .into_any_element(),
        );
        if let Some(message) = &text.first_message {
            contents.push(detail_panel::divider(cx).into_any_element());
            contents.push(section_label("FIRST MESSAGE", cx).into_any_element());
            contents.push(
                detail_panel::first_message(&entry.name, picture, message, &code_copy, window, cx)
                    .debug_selector(|| WIZARD_FIRST_MESSAGE_SELECTOR.to_owned())
                    .into_any_element(),
            );
        }
        // Without its own id every character would share one scroll position.
        side_panel(
            format!("new-chat-detail-scroll-{}", entry.id).into(),
            contents,
            cx,
        )
    }
}

impl CardGridHost for NewChatWizard {
    type Id = CharacterId;

    const SOURCE: &'static str = "the characters";

    fn card_grid(&self) -> &CardGrid {
        &self.character.grid
    }

    fn card_grid_mut(&mut self) -> &mut CardGrid {
        &mut self.character.grid
    }

    fn stored_cards(&self) -> Option<Result<&[LibraryEntry<CharacterId>], &str>> {
        Some(match self.offer.as_ref()? {
            Ok(offer) => Ok(offer.characters.as_slice()),
            Err(error) => Err(error.as_str()),
        })
    }

    fn card_element_selector(&self, _: CardKind, id: &CharacterId) -> String {
        new_chat_card_selector(id)
    }

    fn card_mark(&self, id: &CharacterId) -> Option<bool> {
        Some(self.chosen_character() == Some(id))
    }

    fn card_width(&self, _: CardState) -> Pixels {
        CARD_WIDTH
    }

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        self.character.grid.place_cursor(cursor);
        self.describe_character(cx);
    }

    fn open_card(
        &mut self,
        position: usize,
        _: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .character
            .grid
            .entry(self.all_cards(), position)
            .map(|entry| entry.id.clone())
        else {
            return;
        };
        self.set_card_cursor(Some(position), cx);
        window.focus(self.character.grid.focus(), cx);
        self.toggle_character(id, cx);
    }

    fn load_card_pictures(&mut self, requests: Vec<PictureRequest>, cx: &mut Context<Self>) {
        cx.emit(WizardEvent::LoadPictures(requests));
    }
}
