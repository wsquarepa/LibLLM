//! The new-chat wizard: a modal that starts a chat in three steps, which choose the characters, a
//! persona, and a sampling preset with, for a group of two or more characters, its settings.
//!
//! The view owns what it displays and the choices made so far, and reports what it needs as a
//! `WizardEvent`. [`AppView`](crate::app_view::AppView) reads what it offers, opens it in a dialog
//! and stores the chat.

mod character_step;
mod finalize_step;
mod persona_step;
mod picker;

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::LibraryEntries;
use adamantine_app::data_operation::DataOperations;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::sampling::SamplingPreset;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Image, Pixels, Render,
    Role, SharedString, Size, Window, actions, div, prelude::*, px, size,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use uuid::Uuid;

use self::character_step::CharacterStep;
use self::finalize_step::{FinalizeStep, Subject};
pub use self::persona_step::PersonaPick;
use self::persona_step::PersonaStep;
pub(crate) use self::persona_step::missing_default_persona;
use self::picker::{CardPicker, PickerEvent};
use crate::dialog_controls::{CutLine, DIALOG_BORDER, close_button, dialog_size, labelled_button};
use crate::group_settings::GroupChoices;
use crate::keyboard::NEW_CHAT_CONTEXT;
use crate::library::{CardGridHost as _, FocusFilter, PictureRequest};
use crate::portrait::PortraitId;
use crate::theme::type_scale::{HEADING_SIZE, SUPPORTING_SIZE};

pub const NEW_CHAT_WIZARD_SELECTOR: &str = "new-chat-wizard";
pub const WIZARD_NEXT_SELECTOR: &str = "new-chat-next";
pub const WIZARD_BACK_SELECTOR: &str = "new-chat-back";
pub const WIZARD_CLOSE_SELECTOR: &str = "new-chat-close";
pub const WIZARD_HEADER_SELECTOR: &str = "new-chat-header";
pub const WIZARD_FOOTER_SELECTOR: &str = "new-chat-footer";
pub const WIZARD_FILTER_SELECTOR: &str = "new-chat-filter";
pub const WIZARD_DETAIL_SELECTOR: &str = "new-chat-detail";
pub const WIZARD_NOTE_SELECTOR: &str = "new-chat-note";
pub const WIZARD_ERROR_SELECTOR: &str = "new-chat-error";
const WIZARD_ERROR_DETAILS_SELECTOR: &str = "new-chat-error-details";
/// The ways on from a Library without characters.
pub const WIZARD_WITHOUT_CHARACTER_SELECTOR: &str = "new-chat-without-character";
pub const WIZARD_IMPORT_SELECTOR: &str = "new-chat-import";
pub const WIZARD_CREATE_SELECTOR: &str = "new-chat-create";
pub const WIZARD_SUMMARY_SELECTOR: &str = "new-chat-summary";
pub const WIZARD_FIRST_MESSAGE_SELECTOR: &str = "new-chat-first-message";
pub const WIZARD_PRESET_SELECTOR: &str = "new-chat-preset";
/// The preset select's last option, which opens the editor for a new preset.
pub const WIZARD_NEW_PRESET_SELECTOR: &str = "new-chat-preset-option-new";

/// The wizard's name for assistive technology and over the report of a failure.
const TITLE: &str = "New session";
/// The smallest the modal is drawn; it grows with the window and shrinks to fit a smaller one.
pub(crate) const DIALOG_MINIMUM_SIZE: Size<Pixels> = size(px(780.), px(540.));
/// Inside the header and footer, left and right.
const BAR_PADDING_X: Pixels = px(16.);
/// Inside the header and footer, above and below.
const BAR_PADDING_Y: Pixels = px(12.);
/// Between the items of the header and the footer.
const BAR_GAP: Pixels = px(8.);
const CHOOSE_A_CHARACTER: &str = "Choose a character to continue";
const NO_CHARACTERS: &str = "No characters yet";
const CHOOSE_A_PERSONA: &str = "Choose a persona to continue";

actions!(new_chat, [NextStep]);

/// Names a character's card so headless tests can click it.
pub fn new_chat_card_selector(id: &CharacterId) -> String {
    format!("new-chat-character-{id}")
}

/// Names a persona's card (`None` for "no persona") so headless tests can click it.
pub fn new_chat_persona_selector(id: Option<&PersonaId>) -> String {
    id.map_or_else(
        || "new-chat-persona-none".to_owned(),
        |id| format!("new-chat-persona-{id}"),
    )
}

/// Names a sampling preset's option in the open select so headless tests can click it.
pub fn new_chat_preset_selector(id: Uuid) -> String {
    format!("new-chat-preset-option-{id}")
}

/// Why a card cannot be read, for each one that cannot.
pub(crate) type UnreadableCards = HashMap<PortraitId, String>;

/// What the wizard offers, as stored.
pub(crate) struct NewChatOffer {
    pub(crate) cards: LibraryEntries,
    pub(crate) unreadable: UnreadableCards,
    pub(crate) presets: Vec<SamplingPreset>,
}

/// The chat the user asked for on the last step.
#[derive(Clone, Debug)]
pub(crate) struct ChosenChat {
    pub(crate) cast: ChosenCast,
    pub(crate) persona: Option<PersonaId>,
    pub(crate) sampling_preset: Uuid,
}

/// Who the chat the user asked for is with.
#[derive(Clone, Debug)]
pub(crate) enum ChosenCast {
    Character(CharacterId),
    Group(GroupChoices),
}

pub(crate) enum WizardEvent {
    /// Answered by closing the wizard and opening a session without a character.
    StartWithoutCharacter,
    /// Answered, as [`Self::CreateCharacter`] is, by [`NewChatWizard::list_cards`].
    ImportCharacter,
    CreateCharacter,
    /// Answered to the picker that asks.
    LoadPictures(Entity<CardPicker>, Vec<PictureRequest>),
    /// Answered by closing the wizard, or by [`NewChatWizard::fail`].
    Create(ChosenChat),
    /// Answered by [`NewChatWizard::choose_preset`] once the editor saves a new preset.
    NewSamplingPreset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Character,
    Persona,
    Finalize,
}

impl Step {
    const COUNT: usize = 3;

    fn number(self) -> usize {
        match self {
            Self::Character => 1,
            Self::Persona => 2,
            Self::Finalize => 3,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Character => "Choose characters",
            Self::Persona => "Choose a persona",
            Self::Finalize => "Finalize",
        }
    }

    fn previous(self) -> Option<Self> {
        match self {
            Self::Character => None,
            Self::Persona => Some(Self::Character),
            Self::Finalize => Some(Self::Persona),
        }
    }

    fn announcement(self) -> String {
        format!("Step {} of {}", self.number(), Self::COUNT)
    }
}

pub struct NewChatWizard {
    step: Step,
    character: CharacterStep,
    persona: PersonaStep,
    finalize: FinalizeStep,
    /// Whether an import can start, which waits for any running data operation.
    data_operations: DataOperations,
    /// Why the last attempt to store the chat failed, until the step or the stored cards change.
    failure: Option<SharedString>,
    /// Whether the chat asked for is being stored. The choices it is made of take no input until
    /// then: the wizard closes, or [`Self::fail`] hands them back.
    creating: bool,
    focus: FocusHandle,
}

impl EventEmitter<WizardEvent> for NewChatWizard {}

impl Focusable for NewChatWizard {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NewChatWizard {
    /// `default_persona` is the persona the saved config names, if it names one.
    pub(crate) fn new(
        offer: NewChatOffer,
        default_persona: Option<PersonaId>,
        data_operations: DataOperations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let NewChatOffer {
            cards,
            unreadable,
            presets,
        } = offer;
        let mut finalize = FinalizeStep::new(window, cx);
        finalize.load(&presets, window, cx);
        let mut wizard = Self {
            step: Step::Character,
            character: CharacterStep::new(window, cx),
            persona: PersonaStep::new(default_persona, window, cx),
            finalize,
            data_operations,
            failure: None,
            creating: false,
            focus: cx.focus_handle(),
        };
        wizard.refuse_cards(unreadable, cx);
        wizard.list_cards(cards, window, cx);
        wizard.persona.preselect(cx);
        wizard
    }

    /// Lists `presets` again, which the Library changed.
    pub(crate) fn list_presets(
        &mut self,
        presets: &[SamplingPreset],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finalize.load(presets, window, cx);
        cx.notify();
    }

    /// Chooses the preset `id`, which the editor just saved.
    pub(crate) fn choose_preset(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.finalize.choose(id, window, cx);
        cx.notify();
    }

    /// Shows the card the user activated as chosen, or no longer, and passes on what a step's
    /// picker needs read.
    fn picker_event(
        &mut self,
        picker: Entity<CardPicker>,
        event: &PickerEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            PickerEvent::Activated(Some(PortraitId::Character(id))) => {
                self.toggle_character(id.clone(), cx);
            }
            PickerEvent::Activated(Some(PortraitId::Persona(id))) => {
                self.persona.choose(PersonaPick::Persona(id.clone()), cx);
            }
            PickerEvent::Activated(None) => self.persona.choose(PersonaPick::Without, cx),
            PickerEvent::LoadPictures(requests) => {
                cx.emit(WizardEvent::LoadPictures(picker, requests.clone()));
            }
        }
    }

    /// Refuses the cards in `unreadable`, for the reason it gives for each, and no others.
    pub(crate) fn refuse_cards(&mut self, unreadable: UnreadableCards, cx: &mut Context<Self>) {
        for picker in [&self.character.picker, &self.persona.picker] {
            picker.update(cx, |picker, cx| picker.refuse_cards(unreadable.clone(), cx));
        }
    }

    /// Shows `picture` as the one stored as `stored` now, which the Library changed.
    pub(crate) fn show_changed_picture(
        &mut self,
        stored: PictureRequest,
        picture: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        let picker = match stored.target {
            PortraitId::Character(_) => &self.character.picker,
            PortraitId::Persona(_) => &self.persona.picker,
        };
        picker.update(cx, |picker, cx| {
            picker.show_changed_picture(stored, picture, cx);
        });
    }

    /// The cards of the current step, unless it has none.
    fn picker(&self) -> Option<&Entity<CardPicker>> {
        match self.step {
            Step::Character => Some(&self.character.picker),
            Step::Persona => Some(&self.persona.picker),
            Step::Finalize => None,
        }
    }

    /// The accessible labels of the cards the step lists, in order.
    pub fn card_labels(&self, cx: &App) -> Vec<String> {
        self.picker()
            .map(|picker| picker.read(cx).listed_labels())
            .unwrap_or_default()
    }

    /// The picture the step's card of `id` shows, once it has arrived.
    pub fn picture<'a>(&self, id: &PortraitId, cx: &'a App) -> Option<&'a Arc<Image>> {
        self.picker()?.read(cx).picture(id)
    }

    /// Why the last attempt to pick a card did nothing.
    pub fn note(&self, cx: &App) -> Option<SharedString> {
        self.picker()?.read(cx).note().cloned()
    }

    /// The stored text the detail panel shows for the card it describes.
    pub fn about(&self, cx: &App) -> Option<String> {
        self.picker()?.read(cx).about()
    }

    /// The detail panel's markdown as its views render it, top to bottom: the markup is gone,
    /// and what it stands for is laid out as text.
    pub fn detail_rendered_text(&self, cx: &App) -> Vec<String> {
        let Some(picker) = self.picker() else {
            return Vec::new();
        };
        let text = picker.read(cx).detail_text();
        [&text.about, &text.first_message]
            .into_iter()
            .flatten()
            .map(|view| view.read(cx).rendered_text().as_str().trim_end().to_owned())
            .collect()
    }

    /// The words that announce the current step.
    pub fn announcement(&self) -> String {
        self.step.announcement()
    }

    /// The error shown in the footer: why the chat could not be stored, or else on the character
    /// step, why the characters cannot make a group, and on the persona step, why the default
    /// persona is not preselected.
    pub fn error(&self) -> Option<SharedString> {
        self.failure.clone().or_else(|| match self.step {
            Step::Character => self.character.cast.problem(),
            Step::Persona => self.persona.problem.clone(),
            Step::Finalize => None,
        })
    }

    /// The footer's account of the step: how many characters are selected, which persona is, or
    /// on the last step what finishing creates. A step with nothing chosen says what to do.
    pub fn summary(&self, cx: &App) -> Option<String> {
        match self.step {
            Step::Character if self.has_no_characters(cx) => Some(NO_CHARACTERS.to_owned()),
            Step::Character => Some(match self.character.cast.members().len() {
                0 => CHOOSE_A_CHARACTER.to_owned(),
                1 => "1 character selected".to_owned(),
                count => format!("{count} characters selected"),
            }),
            Step::Persona => Some(match self.persona() {
                PersonaPick::Undecided => CHOOSE_A_PERSONA.to_owned(),
                PersonaPick::Without => persona_step::WITHOUT_LABEL.to_owned(),
                PersonaPick::Persona(_) => self.persona.chosen_name(cx)?.to_owned(),
            }),
            Step::Finalize => {
                if let Some(missing) = self.missing_choice() {
                    return Some(missing.to_owned());
                }
                let persona = self.persona.chosen_name(cx);
                Some(finalize_step::summary(self.subject()?, persona))
            }
        }
    }

    /// Who the last step says the chat is with.
    fn subject(&self) -> Option<Subject<'_>> {
        match self.character.cast.members() {
            [] => None,
            [character] => Some(Subject::Character(&character.name)),
            members => Some(Subject::Group {
                members: members.len(),
            }),
        }
    }

    /// What to choose again before a session can be created, since the Library can delete what was
    /// chosen on an earlier step.
    fn missing_choice(&self) -> Option<&'static str> {
        if self.character.cast.members().is_empty() {
            Some(CHOOSE_A_CHARACTER)
        } else if *self.persona() == PersonaPick::Undecided {
            Some(CHOOSE_A_PERSONA)
        } else {
            None
        }
    }

    /// Takes no input while the chat asked for is stored.
    pub(crate) fn wait_for_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.failure = None;
        self.creating = true;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Says why the chat asked for could not be stored, and takes input again.
    pub(crate) fn fail(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = false;
        self.failure = Some(message.into());
        if self.focus.is_focused(window) {
            window.focus(&self.step_focus(cx), cx);
        }
        cx.notify();
    }

    /// The control the current step starts on.
    pub(crate) fn step_focus(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Character if self.has_no_characters(cx) => {
                self.character.without_character.clone()
            }
            Step::Character => self.character.picker.read(cx).filter_focus(cx),
            Step::Persona => self.persona.picker.read(cx).filter_focus(cx),
            Step::Finalize => self.finalize_focus(cx),
        }
    }

    fn go_to(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.picker() {
            picker.update(cx, |picker, cx| picker.show_note(None, cx));
        }
        self.step = step;
        self.failure = None;
        if step == Step::Finalize {
            self.prepare_finalize(cx);
        }
        window.focus(&self.step_focus(cx), cx);
        cx.notify();
    }

    fn can_advance(&self) -> bool {
        match self.step {
            Step::Character => {
                let cast = &self.character.cast;
                !cast.members().is_empty() && cast.problem().is_none()
            }
            Step::Persona => *self.persona() != PersonaPick::Undecided,
            Step::Finalize => !self.creating && self.missing_choice().is_none(),
        }
    }

    /// Goes to the next step, or on the last one asks for the chat.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_advance() {
            return;
        }
        match self.step {
            Step::Character => self.go_to(Step::Persona, window, cx),
            Step::Persona => self.go_to(Step::Finalize, window, cx),
            Step::Finalize => self.create(cx),
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let chosen = &self.character.cast;
        let cast = match chosen.members() {
            [] => return,
            [character] => ChosenCast::Character(character.id.clone()),
            _ => ChosenCast::Group(self.group_settings().read(cx).choices(chosen, cx)),
        };
        let persona = match self.persona() {
            PersonaPick::Undecided => return,
            PersonaPick::Without => None,
            PersonaPick::Persona(persona) => Some(persona.clone()),
        };
        cx.emit(WizardEvent::Create(ChosenChat {
            cast,
            persona,
            sampling_preset: self.sampling_preset(),
        }));
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let close =
            close_button(WIZARD_CLOSE_SELECTOR, cx.theme().foreground).on_click(|_, window, cx| {
                window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
            });
        h_flex()
            .debug_selector(|| WIZARD_HEADER_SELECTOR.to_owned())
            .flex_shrink_0()
            .gap(BAR_GAP)
            .px(BAR_PADDING_X)
            .py(BAR_PADDING_Y)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_size(HEADING_SIZE)
                    .font_semibold()
                    .child(self.step.title()),
            )
            .child(
                div()
                    .id("new-chat-step-label")
                    .role(Role::Status)
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(self.step.announcement()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .debug_selector(|| WIZARD_CLOSE_SELECTOR.to_owned())
                    .child(close),
            )
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        match self.step {
            Step::Character if self.has_no_characters(cx) => {
                self.no_characters_body(cx).into_any_element()
            }
            Step::Character => self.character.picker.clone().into_any_element(),
            Step::Persona => self.persona.picker.clone().into_any_element(),
            Step::Finalize => self.finalize_body(cx).into_any_element(),
        }
    }

    /// [`Self::summary`] as the footer draws it.
    fn summary_element(&self, cx: &App) -> Option<AnyElement> {
        if self.step == Step::Finalize
            && self.missing_choice().is_none()
            && let Some(subject) = self.subject()
        {
            let persona = self.persona.chosen_name(cx);
            return Some(finalize_step::styled_summary(subject, persona, cx).into_any_element());
        }
        Some(SharedString::from(self.summary(cx)?).into_any_element())
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let back = self.step.previous().map(|previous| {
            div()
                .debug_selector(|| WIZARD_BACK_SELECTOR.to_owned())
                .child(
                    labelled_button(
                        WIZARD_BACK_SELECTOR,
                        Some(IconName::ArrowLeft),
                        "Back",
                        None,
                    )
                    .ghost()
                    .disabled(self.creating)
                    .on_click(cx.listener(move |wizard, _, window, cx| {
                        wizard.go_to(previous, window, cx);
                    })),
                )
        });
        let (leading, label, trailing) = match self.step {
            Step::Finalize => (Some(IconName::Check), "Create session", None),
            Step::Character | Step::Persona => (None, "Next", Some(IconName::ArrowRight)),
        };
        let next = div()
            .debug_selector(|| WIZARD_NEXT_SELECTOR.to_owned())
            .child(
                labelled_button(WIZARD_NEXT_SELECTOR, leading, label, trailing)
                    .primary()
                    .disabled(!self.can_advance())
                    .on_click(cx.listener(|wizard, _, window, cx| wizard.advance(window, cx))),
            );
        let summary = self.summary_element(cx).map(|summary| {
            div()
                .debug_selector(|| WIZARD_SUMMARY_SELECTOR.to_owned())
                .min_w_0()
                .truncate()
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child(summary)
        });
        let spacer = div().flex_1();
        h_flex()
            .debug_selector(|| WIZARD_FOOTER_SELECTOR.to_owned())
            .flex_shrink_0()
            .gap(BAR_GAP)
            .px(BAR_PADDING_X)
            .py(BAR_PADDING_Y)
            .border_t_1()
            .border_color(cx.theme().border)
            .children(back)
            // An error takes the summary's place.
            .map(|footer| match (self.error(), self.step) {
                (Some(reason), _) => footer.child(CutLine {
                    failed: true,
                    selector: WIZARD_ERROR_SELECTOR,
                    details_selector: WIZARD_ERROR_DETAILS_SELECTOR,
                    title: TITLE,
                    report: reason.clone(),
                    reason,
                }),
                // The persona's name sits beside the button that moves on with it.
                (None, Step::Persona) => footer.child(spacer).children(summary),
                (None, Step::Character | Step::Finalize) => footer.children(summary).child(spacer),
            })
            .child(next)
    }
}

impl Render for NewChatWizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).height;
        let step = self.step;
        v_flex()
            .id("new-chat-wizard")
            .debug_selector(|| NEW_CHAT_WIZARD_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label(TITLE)
            .key_context(NEW_CHAT_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|wizard, _: &NextStep, window, cx| {
                wizard.advance(window, cx);
            }))
            .on_action(cx.listener(|wizard, _: &FocusFilter, window, cx| {
                if wizard.step == Step::Finalize {
                    cx.propagate();
                } else {
                    window.focus(&wizard.step_focus(cx), cx);
                }
            }))
            .when(self.creating, |wizard| {
                // Tab would take the focus from the wizard itself into the step.
                wizard.capture_key_down(|_, _, cx| cx.stop_propagation())
            })
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .child(self.header(cx))
            .child(
                // GPUI has no live region, so each step is a group of its own: moving the focus
                // into it makes a screen reader read the group's name. Use a live region once
                // GPUI offers one.
                div()
                    .id(("new-chat-step", step.number()))
                    .role(Role::Group)
                    .aria_label(format!("{}: {}", step.announcement(), step.title()))
                    .flex_1()
                    .min_h_0()
                    .child(self.body(cx))
                    .when(self.creating, |step| {
                        step.child(div().absolute().inset_0().occlude())
                    }),
            )
            .child(self.footer(cx))
    }
}
