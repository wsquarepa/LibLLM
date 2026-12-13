//! Step 1: the character grid with its filter, and beside it the About text and first message of
//! the card at the cursor, or without one the first listed card.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::LibraryEntry;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{MAX_GROUP_SIZE, MIN_GROUP_SIZE};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Image, Pixels,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};

use super::{
    CARD_WIDTH, DETAIL_IDENTITY, NewChatWizard, PICKER_GAP, PICKER_PADDING, Step,
    WIZARD_CREATE_SELECTOR, WIZARD_FIRST_MESSAGE_SELECTOR, WIZARD_IMPORT_SELECTOR,
    WIZARD_WITHOUT_CHARACTER_SELECTOR, WizardEvent, filter_field, new_chat_card_selector,
    on_keyboard_focus, picker_grid_width, picker_note, side_panel,
};
use crate::detail_panel::{self, section_label};
use crate::dialog_controls::{labelled_button, tab_stop_focus};
use crate::library::{
    CardGrid, CardGridHost, CardKind, DetailText, GRID_RING, Layout, NO_DESCRIPTION,
    PictureRequest, matching_positions, render_card_grid,
};
use crate::portrait::PortraitId;
use crate::portrait_card::CardState;
use crate::theme::type_scale::SUPPORTING_SIZE;

const SEARCH_LABEL: &str = "Search characters";
const NOTHING_LISTED: &str = "No character to show";
const WAYS_ON: &str = "Start right away, or add a character first.";
/// The column of the ways on from a Library without characters.
const WAYS_ON_WIDTH: Pixels = px(280.);

/// Where the check that the chosen characters can make a group stands.
enum CastCheck {
    /// Fewer than a group are chosen, or the chosen group was checked and can be made.
    Passed,
    /// The chosen group is being checked.
    Pending,
    /// The chosen group cannot be made, for this reason.
    Refused(SharedString),
}

pub(super) struct CharacterStep {
    grid: CardGrid,
    filter: Entity<InputState>,
    /// The focus of "Start without a character", which the step starts on while no character is
    /// stored.
    without_character: FocusHandle,
    /// The character whose texts `detail_text` holds.
    described: Option<CharacterId>,
    detail_text: DetailText,
    /// The chosen characters in the order picked, which is the cast order of a group. The filter
    /// can hide them without dropping them.
    chosen: Vec<CharacterId>,
    cast_check: CastCheck,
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
            without_character: tab_stop_focus(cx),
            described: None,
            detail_text: DetailText::default(),
            chosen: Vec::new(),
            cast_check: CastCheck::Passed,
            _subscriptions: [filter_subscription, focus_subscription],
        }
    }

    pub(super) fn detail_text(&self) -> &DetailText {
        &self.detail_text
    }

    /// Why the chosen characters cannot make a group, once they have been checked.
    pub(super) fn problem(&self) -> Option<&str> {
        match &self.cast_check {
            CastCheck::Refused(problem) => Some(problem),
            CastCheck::Passed | CastCheck::Pending => None,
        }
    }

    /// Whether the chosen characters are known to be a chat that can be made: one character, or
    /// a group whose check has answered that it can.
    pub(super) fn cast_passed(&self) -> bool {
        !self.chosen.is_empty() && matches!(self.cast_check, CastCheck::Passed)
    }

    pub(super) fn without_character_focus(&self) -> FocusHandle {
        self.without_character.clone()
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

    /// The chosen characters in the order picked. Two or more make a group.
    pub fn chosen_characters(&self) -> &[CharacterId] {
        &self.character.chosen
    }

    /// Takes the answer to [`WizardEvent::CheckCast`]. One about characters no longer chosen is
    /// dropped.
    pub(crate) fn cast_checked(
        &mut self,
        members: &[CharacterId],
        problem: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.chosen_characters() == members {
            self.character.cast_check = match problem {
                Some(problem) => CastCheck::Refused(problem.into()),
                None => CastCheck::Passed,
            };
            cx.notify();
        }
    }

    /// Asks for the check of a choice that makes a group, which only the stored cards settle.
    fn check_cast(&mut self, cx: &mut Context<Self>) {
        if self.chosen_characters().len() >= MIN_GROUP_SIZE {
            self.character.cast_check = CastCheck::Pending;
            cx.emit(WizardEvent::CheckCast(self.character.chosen.clone()));
        } else {
            self.character.cast_check = CastCheck::Passed;
        }
    }

    /// The listed fields of the chosen characters, in the order picked.
    pub(super) fn chosen_entries(&self) -> Vec<&LibraryEntry<CharacterId>> {
        self.chosen_characters()
            .iter()
            .filter_map(|chosen| {
                self.offer
                    .characters
                    .iter()
                    .find(|entry| entry.id == *chosen)
            })
            .collect()
    }

    /// Why the character `id` cannot be read, if it cannot.
    fn card_problem(&self, id: &CharacterId) -> Option<&str> {
        self.offer.unreadable.get(id).map(String::as_str)
    }

    /// Refuses the cards in `unreadable`, for the reason it gives for each, and no others.
    pub(crate) fn refuse_cards(
        &mut self,
        unreadable: HashMap<CharacterId, String>,
        cx: &mut Context<Self>,
    ) {
        self.offer.unreadable = unreadable;
        cx.notify();
    }

    /// Lists `characters`, which the store holds by now. While the step that chooses among them
    /// shows, a chosen one that is gone is dropped, and the focus stays in the step when its
    /// ways on give way to the grid or the other way round. A later step keeps its choices, so
    /// that creating the chat says what is missing, until Back leads to the first one.
    pub(crate) fn list_characters(
        &mut self,
        characters: Vec<LibraryEntry<CharacterId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_empty = self.offer.characters.is_empty();
        self.offer.characters = characters;
        self.refilter(cx);
        if self.step != Step::Character {
            return;
        }
        self.drop_deleted_choices(cx);
        if was_empty != self.offer.characters.is_empty() && self.focus.contains_focused(window, cx)
        {
            window.focus(&self.step_focus(cx), cx);
        }
    }

    /// Drops the chosen characters that are no longer stored.
    pub(super) fn drop_deleted_choices(&mut self, cx: &mut Context<Self>) {
        let stored = &self.offer.characters;
        let chosen = &mut self.character.chosen;
        let before = chosen.len();
        chosen.retain(|chosen| stored.iter().any(|entry| entry.id == *chosen));
        if chosen.len() != before {
            self.check_cast(cx);
        }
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

    /// Chooses the character, or drops it when it is already chosen. A card that cannot be read
    /// is refused, as is one more than a group holds.
    fn toggle_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        self.note = None;
        let chosen = self
            .chosen_characters()
            .iter()
            .position(|member| *member == id);
        if let Some(position) = chosen {
            self.character.chosen.remove(position);
            self.check_cast(cx);
        } else if let Some(problem) = self.card_problem(&id) {
            self.note = Some(format!("This card cannot be read: {problem}").into());
        } else if self.chosen_characters().len() == MAX_GROUP_SIZE {
            self.note =
                Some(format!("A group chat takes at most {MAX_GROUP_SIZE} characters").into());
        } else {
            self.character.chosen.push(id);
            self.check_cast(cx);
        }
        cx.notify();
    }

    /// The step while no character is stored: the ways on, in place of the grid.
    pub(super) fn no_characters_body(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let busy = self.data_operations.running().is_some();
        let way_on = |selector: &'static str, label, event: fn() -> WizardEvent| {
            labelled_button(selector, None, label, None)
                .debug_selector(move || selector.to_owned())
                .w_full()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event())))
        };
        v_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w(WAYS_ON_WIDTH)
                .gap(PICKER_GAP)
                .child(
                    div()
                        .text_center()
                        .text_color(cx.theme().muted_foreground)
                        .child(WAYS_ON),
                )
                .child(
                    way_on(
                        WIZARD_WITHOUT_CHARACTER_SELECTOR,
                        "Start without a character",
                        || WizardEvent::StartWithoutCharacter,
                    )
                    .track_focus(&self.character.without_character)
                    .primary(),
                )
                .child(
                    way_on(WIZARD_IMPORT_SELECTOR, "Import a character…", || {
                        WizardEvent::ImportCharacter
                    })
                    .disabled(busy),
                )
                .child(way_on(
                    WIZARD_CREATE_SELECTOR,
                    "Create a character…",
                    || WizardEvent::CreateCharacter,
                )),
        )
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
        Some(Ok(self.offer.characters.as_slice()))
    }

    fn card_element_selector(&self, _: CardKind, id: &CharacterId) -> String {
        new_chat_card_selector(id)
    }

    fn card_mark(&self, id: &CharacterId) -> Option<bool> {
        Some(self.chosen_characters().contains(id))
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use adamantine_core::character::CharacterId;
    use gpui::TestAppContext;

    use super::super::NewChatOffer;
    use super::NewChatWizard;

    #[gpui::test]
    fn next_waits_for_the_answer_to_the_check_of_a_group(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (wizard, visual) = cx.add_window_view(|window, cx| {
            let offer = NewChatOffer {
                characters: Vec::new(),
                unreadable: HashMap::new(),
                personas: Vec::new(),
                persona_entries: Vec::new(),
                presets: Vec::new(),
            };
            NewChatWizard::new(
                offer,
                Default::default(),
                None,
                Default::default(),
                window,
                cx,
            )
        });
        let [ada, bob] = [CharacterId::generate(), CharacterId::generate()];

        wizard.update(visual, |wizard, cx| {
            wizard.toggle_character(ada.clone(), cx);
            assert!(wizard.can_advance(), "one character needs no check");
            wizard.toggle_character(bob.clone(), cx);
            assert!(!wizard.can_advance(), "the group is still being checked");
            wizard.cast_checked(&[ada, bob], None, cx);
            assert!(wizard.can_advance());
        });
    }
}
