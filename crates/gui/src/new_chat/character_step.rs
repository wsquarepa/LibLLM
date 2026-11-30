//! Step 1: the character grid with its filter, and beside it the About text and first message of
//! the card at the cursor.

use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Image, Pixels, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

use super::{
    GAP, NewChatWizard, WIZARD_FIRST_MESSAGE_SELECTOR, WIZARD_NOTE_SELECTOR, WizardEvent,
    new_chat_card_selector,
};
use crate::library::{
    CardGrid, CardGridHost, CardKind, DetailText, NO_DESCRIPTION, PictureRequest,
    matching_positions, render_card_grid, written,
};
use crate::markdown::read_only_markdown;

const DETAIL_WIDTH: Pixels = px(260.);
const GROUPS_UNAVAILABLE: &str = "Group chats are not available yet";
const CHOOSE_A_CHARACTER: &str = "Choose a character to continue";
const NOTHING_AT_CURSOR: &str = "Move to a character to see its details";

pub(super) struct CharacterStep {
    grid: CardGrid,
    filter: Entity<InputState>,
    detail_text: DetailText,
    /// The slug of the chosen character, which the filter can hide without dropping.
    chosen: Option<String>,
    /// Why the last attempt to choose or to advance did nothing.
    pub(super) note: Option<SharedString>,
    _filter_subscription: Subscription,
}

impl CharacterStep {
    pub(super) fn new(window: &mut Window, cx: &mut Context<NewChatWizard>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name"));
        let filter_subscription = cx.subscribe(&filter, |wizard, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                wizard.refilter(cx);
            }
        });
        Self {
            grid: CardGrid::new(cx),
            filter,
            detail_text: DetailText::default(),
            chosen: None,
            note: None,
            _filter_subscription: filter_subscription,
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

    /// Why the last attempt to choose a character or to leave the step did nothing.
    pub fn note(&self) -> Option<&str> {
        self.character.note.as_deref()
    }

    /// The About text the side panel shows for the card at the cursor.
    pub fn about(&self) -> Option<String> {
        self.cursor_card().map(|entry| {
            written(entry.about.as_deref())
                .unwrap_or(NO_DESCRIPTION)
                .to_owned()
        })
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
        self.character.note = None;
        match &self.character.chosen {
            Some(chosen) if *chosen == slug => self.character.chosen = None,
            Some(_) => self.character.note = Some(GROUPS_UNAVAILABLE.into()),
            None => match self.card_problem(&slug) {
                Some(problem) => {
                    self.character.note =
                        Some(format!("This card cannot be read: {problem}").into());
                }
                None => self.character.chosen = Some(slug),
            },
        }
        cx.notify();
    }

    pub(super) fn ask_for_a_character(&mut self, cx: &mut Context<Self>) {
        self.character.note = Some(CHOOSE_A_CHARACTER.into());
        cx.notify();
    }

    pub(super) fn character_body(
        &self,
        width: Pixels,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let grid_width = (width - DETAIL_WIDTH - GAP).max(px(0.));
        h_flex()
            .size_full()
            .items_start()
            .gap(GAP)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(GAP)
                    .child(Input::new(&self.character.filter).aria_label("Filter by name"))
                    .child(render_card_grid(
                        self,
                        CardKind::Character,
                        grid_width,
                        false,
                        cx,
                    ))
                    .children(self.character.note.clone().map(|note| {
                        div()
                            .id("new-chat-note")
                            .debug_selector(|| WIZARD_NOTE_SELECTOR.to_owned())
                            .role(Role::Status)
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(note)
                    })),
            )
            .child(
                div()
                    .w(DETAIL_WIDTH)
                    .h_full()
                    .flex_shrink_0()
                    .child(self.side_panel(window, cx)),
            )
    }

    fn side_panel(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let Some(entry) = self.cursor_card() else {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(NOTHING_AT_CURSOR)
                .into_any_element();
        };
        let heading = |text: &'static str| div().font_semibold().child(text);
        let text = &self.character.detail_text;
        v_flex()
            .gap_2()
            .child(div().text_lg().font_semibold().child(entry.name.clone()))
            .children(self.card_problem(&entry.slug).map(|problem| {
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(format!("This card cannot be read: {problem}"))
            }))
            .child(heading("About"))
            .map(|panel| match &text.about {
                Some(about) => {
                    panel.child(div().w_full().child(read_only_markdown(about, window, cx)))
                }
                None => panel.child(NO_DESCRIPTION),
            })
            .when_some(text.first_message.as_ref(), |panel, message| {
                panel.child(heading("First message")).child(
                    div()
                        .debug_selector(|| WIZARD_FIRST_MESSAGE_SELECTOR.to_owned())
                        .w_full()
                        .child(read_only_markdown(message, window, cx)),
                )
            })
            .overflow_y_scrollbar()
            // Without its own id every character would share one scroll position.
            .id(SharedString::from(format!(
                "new-chat-detail-scroll-{}",
                entry.slug
            )))
            .into_any_element()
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
