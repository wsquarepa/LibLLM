//! Step 1: the characters to choose from, and without any, the ways on.

use adamantine_app::characters::LibraryEntries;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::MAX_GROUP_SIZE;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Pixels, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, v_flex};

use super::picker::{CardPicker, PickerWords};
use super::{
    NewChatWizard, Step, WIZARD_CREATE_SELECTOR, WIZARD_IMPORT_SELECTOR,
    WIZARD_WITHOUT_CHARACTER_SELECTOR, WizardEvent,
};
use crate::cast::{Cast, CastMember};
use crate::dialog_controls::{labelled_button, tab_stop_focus};
use crate::library::{CardKind, portrait_entries};
use crate::portrait::PortraitId;

const WORDS: PickerWords = PickerWords {
    kind: CardKind::Character,
    search: "Search characters",
    description: "DESCRIPTION",
    this_card: "This card",
    nothing_listed: "No character to show",
};
const WAYS_ON: &str = "Start right away, or add a character first.";
/// The column of the ways on from a Library without characters, and between them.
const WAYS_ON_WIDTH: Pixels = px(280.);
const WAYS_ON_GAP: Pixels = px(12.);

pub(super) struct CharacterStep {
    pub(super) picker: Entity<CardPicker>,
    /// The chosen characters. The filter can hide them without dropping them.
    pub(super) cast: Cast,
    /// The focus of "Start without a character", which the step starts on while no character is
    /// stored.
    pub(super) without_character: FocusHandle,
    _picked: Subscription,
}

impl CharacterStep {
    pub(super) fn new(window: &mut Window, cx: &mut Context<NewChatWizard>) -> Self {
        let picker = cx.new(|cx| CardPicker::new(&WORDS, None, window, cx));
        let picked = cx.subscribe(&picker, NewChatWizard::picker_event);
        Self {
            picker,
            cast: Cast::default(),
            without_character: tab_stop_focus(cx),
            _picked: picked,
        }
    }

    /// Marks the cards of the cast.
    fn show_cast(&self, cx: &mut Context<NewChatWizard>) {
        let ids = self.cast.ids().into_iter();
        let chosen = ids.map(|id| Some(PortraitId::Character(id))).collect();
        self.picker
            .update(cx, |picker, cx| picker.show_chosen(chosen, None, cx));
        cx.notify();
    }
}

impl NewChatWizard {
    /// The chosen characters in the order picked. Two or more make a group.
    pub fn chosen_characters(&self) -> Vec<CharacterId> {
        self.character.cast.ids()
    }

    /// Lists the characters and personas that the store holds by now, and drops the chosen ones
    /// that are gone. On the first step the focus stays in it when its ways on give way to the grid
    /// or the other way round.
    pub(crate) fn list_cards(
        &mut self,
        LibraryEntries {
            characters,
            personas,
        }: LibraryEntries,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.failure = None;
        let was_empty = self.has_no_characters(cx);
        self.character.cast.relist(&characters);
        self.character.show_cast(cx);
        let cards = portrait_entries(characters);
        self.character
            .picker
            .update(cx, |picker, cx| picker.list(cards, cx));
        self.persona.list(personas, cx);
        match self.step {
            Step::Character => {
                if was_empty != self.has_no_characters(cx)
                    && self.focus.contains_focused(window, cx)
                {
                    window.focus(&self.step_focus(cx), cx);
                }
            }
            Step::Persona => {}
            Step::Finalize => self.prepare_finalize(cx),
        }
    }

    /// Whether no character is stored, so that the first step shows the ways on.
    pub(super) fn has_no_characters(&self, cx: &App) -> bool {
        self.character.picker.read(cx).is_empty()
    }

    /// Chooses the character, or drops it when it is already chosen. One more than a group holds
    /// is refused.
    pub(super) fn toggle_character(&mut self, id: CharacterId, cx: &mut Context<Self>) {
        let cast = &mut self.character.cast;
        if cast.contains(&id) {
            cast.remove(&id);
        } else if cast.is_full() {
            let note = format!("A group chat takes at most {MAX_GROUP_SIZE} characters");
            self.character
                .picker
                .update(cx, |picker, cx| picker.show_note(Some(note.into()), cx));
        } else {
            let card = Some(PortraitId::Character(id.clone()));
            let picker = self.character.picker.read(cx);
            if let Some(name) = picker.card(&card).map(|card| card.name.clone().into()) {
                cast.add(CastMember { id, name });
            }
        }
        self.character.show_cast(cx);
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
                .gap(WAYS_ON_GAP)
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
}
