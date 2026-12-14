//! The picker of the wizard's first two steps: a grid of cards with its filter, and beside it the
//! texts of one of them, the one at the cursor. A narrow window has the cards alone.
//!
//! The wizard decides what choosing a card does, and tells the picker which cards are chosen.

use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    Image, Pixels, Render, Role, SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState, MoveDown};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::persona_step::WITHOUT_DESCRIPTION;
use super::{
    DIALOG_MINIMUM_SIZE, UnreadableCards, WIZARD_DETAIL_SELECTOR, WIZARD_FILTER_SELECTOR,
    WIZARD_FIRST_MESSAGE_SELECTOR, WIZARD_NOTE_SELECTOR, new_chat_card_selector,
    new_chat_persona_selector,
};
use crate::copy_feedback::Confirmation;
use crate::detail_panel::{self, CodeCopy, CopiedBlock, IdentityShape, section_label};
use crate::dialog_controls::{DIALOG_BORDER, dialog_size, search_field};
use crate::library::detail::{DetailText, written};
use crate::library::grid::{
    CardGrid, CardGridHost, Layout, RING as GRID_RING, matching_positions, picture_request,
    render_card_grid, request_pictures,
};
use crate::library::{CardKind, PictureRequest, card_label};
use crate::portrait::PortraitId;
use crate::theme::type_scale::{SECONDARY_SIZE, SUPPORTING_SIZE};

/// The panel beside the grid.
const DETAIL_WIDTH: Pixels = px(280.);
const DETAIL_IDENTITY: IdentityShape = IdentityShape {
    picture_width: px(48.),
    picture_radius: px(10.),
    gap: px(10.),
    line_gap: px(0.),
};
/// Around the grid and its filter, and between them.
const PADDING: Pixels = px(16.);
const GAP: Pixels = px(12.);
const CARD_WIDTH: Pixels = px(104.);

/// What a card stands for: a stored character or persona, or `None` for "No persona".
pub(crate) type CardId = Option<PortraitId>;

/// The words that tell the pickers of the two steps apart.
pub(super) struct PickerWords {
    pub(super) kind: CardKind,
    /// The filter's name and placeholder.
    pub(super) search: &'static str,
    /// Opens the sentence about a card that cannot be read, as in "This card".
    pub(super) this_card: &'static str,
    pub(super) nothing_listed: &'static str,
}

pub(crate) enum PickerEvent {
    /// The user activated this card, which can be read unless it is already chosen.
    Activated(CardId),
    LoadPictures(Vec<PictureRequest>),
}

pub struct CardPicker {
    words: &'static PickerWords,
    cards: Vec<LibraryEntry<CardId>>,
    unreadable: UnreadableCards,
    /// The card marked as the default one.
    default: CardId,
    chosen: Vec<CardId>,
    grid: CardGrid,
    filter: Entity<InputState>,
    /// The card the detail panel shows, whose texts `detail_text` holds.
    described: Option<LibraryEntry<CardId>>,
    detail_text: DetailText,
    /// The code block Copy in the detail panel that confirms the last copy, while it does.
    code_copied: Option<Confirmation<CopiedBlock>>,
    /// Why the last card activated was not chosen.
    note: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<PickerEvent> for CardPicker {}

impl CardPicker {
    pub(super) fn new(
        words: &'static PickerWords,
        default: CardId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(words.search));
        let filtering = cx.subscribe(&filter, |picker, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                picker.refilter(cx);
            }
        });
        let grid = CardGrid::new(cx);
        let entering = cx.on_focus(grid.focus(), window, |_, window, cx| {
            // A mouse press places the cursor by clicking a card.
            if window.last_input_was_keyboard() {
                // Focus listeners run while the window is drawing, when GPUI drops a notification.
                cx.defer_in(window, |picker, _, cx| picker.enter_grid(cx));
            }
        });
        Self {
            words,
            cards: Vec::new(),
            unreadable: UnreadableCards::new(),
            default,
            chosen: Vec::new(),
            grid,
            filter,
            described: None,
            detail_text: DetailText::default(),
            code_copied: None,
            note: None,
            _subscriptions: [filtering, entering],
        }
    }

    /// Lists `cards`, with the cursor nowhere.
    pub(super) fn list(&mut self, cards: Vec<LibraryEntry<CardId>>, cx: &mut Context<Self>) {
        self.grid.drop_changed_pictures(&cards);
        self.cards = cards;
        self.refilter(cx);
    }

    /// Refuses the cards in `unreadable`, for the reason it gives for each, and no others.
    pub(super) fn refuse_cards(&mut self, unreadable: UnreadableCards, cx: &mut Context<Self>) {
        self.unreadable = unreadable;
        cx.notify();
    }

    /// Marks the cards `chosen`.
    pub(super) fn show_chosen(&mut self, chosen: Vec<CardId>, cx: &mut Context<Self>) {
        self.chosen = chosen;
        self.describe(cx);
    }

    /// Says why the last card activated was not chosen, or nothing any more.
    pub(super) fn show_note(&mut self, note: Option<SharedString>, cx: &mut Context<Self>) {
        self.note = note;
        cx.notify();
    }

    /// Why the last attempt to pick a card did nothing.
    pub fn note(&self) -> Option<&SharedString> {
        self.note.as_ref()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// The stored card `id`, listed or filtered out.
    pub(super) fn card(&self, id: &CardId) -> Option<&LibraryEntry<CardId>> {
        self.cards.iter().find(|card| card.id == *id)
    }

    /// Why the card `id` cannot be read, if it cannot.
    pub(super) fn problem(&self, id: &CardId) -> Option<&str> {
        self.unreadable.get(id.as_ref()?).map(String::as_str)
    }

    pub(super) fn filter_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    /// The stored text the detail panel shows for the card it describes.
    pub fn about(&self) -> Option<String> {
        let described = self.described.as_ref().filter(|card| card.id.is_some())?;
        let about = written(described.about.as_deref()).unwrap_or(self.words.kind.no_text());
        Some(about.to_owned())
    }

    /// The detail panel's markdown as its views render it, top to bottom: the markup is gone,
    /// and what it stands for is laid out as text.
    pub fn detail_rendered_text(&self, cx: &App) -> Vec<String> {
        let DetailText {
            about,
            first_message,
        } = &self.detail_text;
        [about, first_message]
            .into_iter()
            .flatten()
            .map(|view| view.read(cx).rendered_text().as_str().trim_end().to_owned())
            .collect()
    }

    /// The picture the card of `id` shows, once it has arrived.
    pub fn picture(&self, id: &PortraitId) -> Option<&Arc<Image>> {
        self.grid.picture(id)
    }

    /// Shows `picture` as the one stored as `stored` now.
    pub(super) fn show_changed_picture(
        &mut self,
        stored: PictureRequest,
        picture: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        self.grid.replace_picture(stored, picture);
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.grid.place_cursor(None);
        let kept = matching_positions(&self.cards, &self.filter.read(cx).value());
        self.grid.list(kept);
        self.describe(cx);
    }

    /// The card described and entered by the keyboard while the cursor is nowhere, in place of the
    /// first listed one: the chosen persona.
    fn starts_on(&self) -> Option<&CardId> {
        match self.words.kind {
            CardKind::Character => None,
            CardKind::Persona => self.chosen.first(),
        }
    }

    /// Puts the cursor where the keyboard enters the grid, unless it has been there before.
    fn enter_grid(&mut self, cx: &mut Context<Self>) {
        if self.grid.cursor().is_some() || self.grid.is_empty() {
            return;
        }
        let start = self
            .starts_on()
            .and_then(|card| self.grid.position_of(&self.cards, card));
        self.set_card_cursor(Some(start.unwrap_or(0)), cx);
    }

    /// Moves the keyboard from the filter to the cards, if any is listed. Taking the focus places
    /// the cursor, as it does on Tab.
    fn leave_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.grid.is_empty() {
            window.focus(self.grid.focus(), cx);
            cx.stop_propagation();
        }
    }

    fn card_to_describe(&self) -> Option<&LibraryEntry<CardId>> {
        self.cursor_card()
            .or_else(|| self.card(self.starts_on()?))
            .or_else(|| self.grid.entry(&self.cards, 0))
    }

    /// Shows the card the detail panel is now for, parsing its texts if it differs from before.
    fn describe(&mut self, cx: &mut Context<Self>) {
        let card = self.card_to_describe();
        if card != self.described.as_ref() {
            let card = card.cloned();
            self.detail_text =
                DetailText::of(card.as_ref().map(|card| (self.words.kind, card)), cx);
            self.described = card;
        }
        cx.notify();
    }

    fn identity(&self, card: &LibraryEntry<CardId>, cx: &App) -> AnyElement {
        let default_mark = self.is_default(card).then(|| {
            div()
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child("Default")
                .into_any_element()
        });
        let lines = default_mark.into_iter().collect();
        detail_panel::identity(DETAIL_IDENTITY, &card.name, self.picture_of(card), lines)
            .into_any_element()
    }

    fn is_default(&self, card: &LibraryEntry<CardId>) -> bool {
        card.id.is_some() && card.id == self.default
    }

    fn picture_of(&self, card: &LibraryEntry<CardId>) -> Option<Arc<Image>> {
        self.grid.picture(card.id.as_ref()?).cloned()
    }

    /// Why a card that cannot be read is refused.
    fn refusal(&self, problem: &str) -> SharedString {
        format!("{} cannot be read: {problem}", self.words.this_card).into()
    }

    /// The grey panel beside the grid.
    fn detail_panel(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut contents = Vec::new();
        // Without its own id every card would share one scroll position.
        let mut id = "new-chat-detail-scroll".to_owned();
        if let Some(card) = &self.described {
            id = format!(
                "{id}-{}",
                self.card_element_selector(self.words.kind, &card.id)
            );
            let text = &self.detail_text;
            let code_copy = CodeCopy::new(
                self.code_copied.as_ref(),
                |picker| &mut picker.code_copied,
                cx,
            );
            contents.push(self.identity(card, cx));
            contents.extend(self.problem(&card.id).map(|problem| {
                div()
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().danger)
                    .child(self.refusal(problem))
                    .into_any_element()
            }));
            contents.push(section_label(self.words.kind.text_heading(), cx).into_any_element());
            let missing = match card.id {
                Some(_) => self.words.kind.no_text(),
                None => WITHOUT_DESCRIPTION,
            };
            contents.push(
                detail_panel::body_text(text.about.as_ref(), missing, &code_copy, window, cx)
                    .into_any_element(),
            );
            if let Some(message) = &text.first_message {
                let picture = self.picture_of(card);
                contents.push(detail_panel::divider(cx).into_any_element());
                contents.push(section_label("FIRST MESSAGE", cx).into_any_element());
                contents.push(
                    detail_panel::first_message(
                        &card.name, picture, message, &code_copy, window, cx,
                    )
                    .debug_selector(|| WIZARD_FIRST_MESSAGE_SELECTOR.to_owned())
                    .into_any_element(),
                );
            }
        } else {
            contents.push(detail_panel::hint(self.words.nothing_listed, cx).into_any_element());
        }
        detail_panel::column(DETAIL_WIDTH, cx)
            .debug_selector(|| WIZARD_DETAIL_SELECTOR.to_owned())
            .child(detail_panel::scrolled(id.into(), contents))
    }
}

impl CardGridHost for CardPicker {
    type Id = CardId;

    fn card_grid(&self) -> &CardGrid {
        &self.grid
    }

    fn card_grid_mut(&mut self) -> &mut CardGrid {
        &mut self.grid
    }

    fn stored_cards(&self) -> Result<&[LibraryEntry<CardId>], &str> {
        Ok(&self.cards)
    }

    fn card_element_selector(&self, _: CardKind, id: &CardId) -> String {
        match id {
            Some(PortraitId::Character(id)) => new_chat_card_selector(id),
            Some(PortraitId::Persona(id)) => new_chat_persona_selector(Some(id)),
            None => new_chat_persona_selector(None),
        }
    }

    /// A character is read with its sessions, and a persona with what matters to the choice.
    fn card_label(&self, card: &LibraryEntry<CardId>) -> String {
        match self.words.kind {
            CardKind::Character => card_label(card),
            CardKind::Persona => {
                let default = self.is_default(card).then_some(", default");
                let unreadable = self.problem(&card.id).map(|_| ", unreadable");
                [Some(card.name.as_str()), default, unreadable]
                    .into_iter()
                    .flatten()
                    .collect()
            }
        }
    }

    fn card_mark(&self, id: &CardId) -> Option<bool> {
        Some(self.chosen.contains(id))
    }

    fn card_width(&self) -> Pixels {
        CARD_WIDTH
    }

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        self.grid.place_cursor(cursor);
        self.describe(cx);
    }

    fn open_card(
        &mut self,
        position: usize,
        _: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .grid
            .entry(&self.cards, position)
            .map(|card| card.id.clone())
        else {
            return;
        };
        self.set_card_cursor(Some(position), cx);
        window.focus(self.grid.focus(), cx);
        self.note = match self.problem(&id) {
            Some(problem) if !self.chosen.contains(&id) => Some(self.refusal(problem)),
            _ => None,
        };
        if self.note.is_none() {
            cx.emit(PickerEvent::Activated(id));
        }
    }

    fn load_card_pictures(&mut self, requests: Vec<PictureRequest>, cx: &mut Context<Self>) {
        cx.emit(PickerEvent::LoadPictures(requests));
    }
}

impl Render for CardPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The panel can show a card that the grid does not draw.
        let described = self.described.as_ref().and_then(picture_request);
        request_pictures(self, described.into_iter().collect(), cx);
        let content = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).width - DIALOG_BORDER * 2.;
        // The grid's focus ring reserves space on each side, which a negative margin gives back
        // so that the cards line up with the filter.
        let layout = Layout::of(window, cx);
        let panel = match layout {
            Layout::Wide => DETAIL_WIDTH,
            Layout::Narrow => px(0.),
        };
        let grid = (content - panel - PADDING * 2. + GRID_RING * 2.).max(px(0.));
        let note = self.note.clone().map(|note| {
            div()
                .id("new-chat-note")
                .debug_selector(|| WIZARD_NOTE_SELECTOR.to_owned())
                .role(Role::Status)
                .flex_shrink_0()
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child(note)
        });
        h_flex()
            .size_full()
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(PADDING)
                    .gap(GAP)
                    .child(
                        div()
                            .debug_selector(|| WIZARD_FILTER_SELECTOR.to_owned())
                            .flex_shrink_0()
                            .capture_action(cx.listener(|picker, _: &MoveDown, window, cx| {
                                picker.leave_filter(window, cx);
                            }))
                            .child(search_field(&self.filter, self.words.search, cx)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .m(-GRID_RING)
                            .child(render_card_grid(self, self.words.kind, grid, layout, cx)),
                    )
                    .children(note),
            )
            .when(layout == Layout::Wide, |step| {
                step.child(self.detail_panel(window, cx))
            })
    }
}
