//! The new-chat wizard: a modal that starts a chat in three steps, which choose a character, a
//! persona and a sampling preset.
//!
//! The view owns what it displays and the choices made so far, and reports what it needs as a
//! `WizardEvent`. [`AppView`](crate::app_view::AppView) opens it in a dialog, reads what it
//! offers and stores the chat.

mod character_step;
mod finalize_step;
mod persona_step;

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{CharacterEntry, LibraryEntry, PersonaEntry};
use adamantine_core::sampling::SamplingPreset;
use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, Image, Pixels, Render, Role,
    SharedString, Size, Window, actions, div, prelude::*, px, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use uuid::Uuid;

use self::character_step::CharacterStep;
use self::finalize_step::FinalizeStep;
pub use self::persona_step::PersonaPick;
use self::persona_step::PersonaStep;
pub(crate) use self::persona_step::missing_default_persona;
use crate::keyboard::NEW_CHAT_CONTEXT;
use crate::library::{FocusFilter, PictureRequest, dialog_size};

pub const NEW_CHAT_WIZARD_SELECTOR: &str = "new-chat-wizard";
pub const WIZARD_NEXT_SELECTOR: &str = "new-chat-next";
pub const WIZARD_BACK_SELECTOR: &str = "new-chat-back";
pub const WIZARD_CANCEL_SELECTOR: &str = "new-chat-cancel";
pub const WIZARD_NOTE_SELECTOR: &str = "new-chat-note";
pub const WIZARD_ERROR_SELECTOR: &str = "new-chat-error";
pub const WIZARD_SUMMARY_SELECTOR: &str = "new-chat-summary";
pub const WIZARD_FIRST_MESSAGE_SELECTOR: &str = "new-chat-first-message";
pub const WIZARD_PRESET_SELECTOR: &str = "new-chat-preset";

/// The modal's preferred size; it shrinks to fit the window.
pub(crate) const DIALOG_WIDTH: Pixels = px(760.);
const DIALOG_MAX_HEIGHT: Pixels = px(580.);
/// The dialog surface's border, on each side.
const DIALOG_BORDER: Pixels = px(1.);
const PADDING: Pixels = px(16.);
const GAP: Pixels = px(12.);

actions!(new_chat, [NextStep]);

/// Names a character's card so headless tests can click it.
pub fn new_chat_card_selector(slug: &str) -> String {
    format!("new-chat-character-{slug}")
}

/// Names a persona's row (`None` for "no persona") so headless tests can click it.
pub fn new_chat_persona_selector(slug: Option<&str>) -> String {
    format!("new-chat-persona-{}", slug.unwrap_or("none"))
}

/// Names a sampling preset's option in the open select so headless tests can click it.
pub fn new_chat_preset_selector(id: Uuid) -> String {
    format!("new-chat-preset-option-{id}")
}

/// What the wizard offers, as stored.
pub(crate) struct NewChatOffer {
    /// The characters as the grid lists them.
    pub(crate) characters: Vec<LibraryEntry>,
    /// The same characters with the reason any of them cannot be read.
    pub(crate) cards: Vec<CharacterEntry>,
    pub(crate) personas: Vec<PersonaEntry>,
    pub(crate) presets: Vec<SamplingPreset>,
}

/// The chat the user asked for on the last step. `character` and `persona` are slugs.
#[derive(Clone, Debug)]
pub(crate) struct ChosenChat {
    pub(crate) character: String,
    pub(crate) persona: Option<String>,
    pub(crate) sampling_preset: Uuid,
}

pub(crate) enum WizardEvent {
    LoadPictures(Vec<PictureRequest>),
    /// Answered by closing the wizard, or by [`NewChatWizard::fail`].
    Create(ChosenChat),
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
            Self::Character => "Choose a character",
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
    /// `None` while the offer is being read.
    offer: Option<Result<NewChatOffer, String>>,
    character: CharacterStep,
    persona: PersonaStep,
    finalize: FinalizeStep,
    /// Why the last attempt to store the chat failed.
    failure: Option<SharedString>,
    focus: FocusHandle,
}

impl EventEmitter<WizardEvent> for NewChatWizard {}

impl Focusable for NewChatWizard {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NewChatWizard {
    /// `default_persona` is the slug the saved config names, if it names one.
    pub(crate) fn new(
        default_persona: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            step: Step::Character,
            offer: None,
            character: CharacterStep::new(window, cx),
            persona: PersonaStep::new(default_persona, cx),
            finalize: FinalizeStep::new(window, cx),
            failure: None,
            focus: cx.focus_handle(),
        }
    }

    /// Shows what was read, or why it could not be. `persona_pictures` is by slug.
    pub(crate) fn load(
        &mut self,
        offer: Result<NewChatOffer, String>,
        persona_pictures: HashMap<String, Arc<Image>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(offer) = &offer {
            self.persona.load(&offer.personas, persona_pictures);
            self.finalize.load(&offer.presets, window, cx);
        }
        self.offer = Some(offer);
        self.refilter(cx);
    }

    /// Whether what the wizard offers, or the reason it cannot be read, has arrived.
    pub fn is_loaded(&self) -> bool {
        self.offer.is_some()
    }

    /// The words that announce the current step.
    pub fn announcement(&self) -> String {
        self.step.announcement()
    }

    /// The error shown inline: why the chat could not be stored, or on the persona step, why
    /// the default persona is not preselected.
    pub fn error(&self) -> Option<&str> {
        self.failure.as_deref().or_else(|| match self.step {
            Step::Persona => self.persona.problem(),
            Step::Character | Step::Finalize => None,
        })
    }

    /// The footer's account of what finishing creates, on the last step.
    pub fn summary(&self) -> Option<String> {
        if self.step != Step::Finalize {
            return None;
        }
        let character = self.chosen_entry()?;
        let persona = self.persona.chosen_name(self.personas());
        Some(finalize_step::summary(&character.name, persona))
    }

    pub(crate) fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.failure = Some(message.into());
        cx.notify();
    }

    fn loaded(&self) -> Option<&NewChatOffer> {
        self.offer.as_ref()?.as_ref().ok()
    }

    fn personas(&self) -> &[PersonaEntry] {
        self.loaded()
            .map(|offer| offer.personas.as_slice())
            .unwrap_or_default()
    }

    /// The control the current step starts on.
    pub(crate) fn step_focus(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Character => self.character.filter_focus(cx),
            Step::Persona => self.persona.focus().clone(),
            Step::Finalize => self.finalize.focus(cx),
        }
    }

    fn go_to(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.failure = None;
        self.character.note = None;
        window.focus(&self.step_focus(cx), cx);
        cx.notify();
    }

    fn can_advance(&self) -> bool {
        match self.step {
            Step::Character => self.chosen_character().is_some(),
            Step::Persona => *self.persona() != PersonaPick::Undecided,
            Step::Finalize => self.loaded().is_some(),
        }
    }

    /// Goes to the next step, or on the last one asks for the chat.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_advance() {
            if self.step == Step::Character {
                self.ask_for_a_character(cx);
            }
            return;
        }
        match self.step {
            Step::Character => self.go_to(Step::Persona, window, cx),
            Step::Persona => self.go_to(Step::Finalize, window, cx),
            Step::Finalize => self.create(cx),
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(character) = self.chosen_character() else {
            return;
        };
        let persona = match self.persona() {
            PersonaPick::Undecided => return,
            PersonaPick::Without => None,
            PersonaPick::Persona(slug) => Some(slug.clone()),
        };
        let chosen = ChosenChat {
            character: character.to_owned(),
            persona,
            sampling_preset: self.sampling_preset(),
        };
        self.failure = None;
        cx.emit(WizardEvent::Create(chosen));
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .child(div().text_lg().font_semibold().child("New chat"))
            .child(
                div()
                    .id("new-chat-step-label")
                    .role(Role::Status)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} \u{b7} {}",
                        self.step.announcement(),
                        self.step.title()
                    )),
            )
    }

    fn body(&self, width: Pixels, window: &Window, cx: &Context<Self>) -> AnyElement {
        match self.step {
            Step::Character => self.character_body(width, window, cx).into_any_element(),
            Step::Persona => self.persona_body(cx).into_any_element(),
            Step::Finalize => self.finalize_body(cx).into_any_element(),
        }
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let back = self.step.previous().map(|previous| {
            div()
                .debug_selector(|| WIZARD_BACK_SELECTOR.to_owned())
                .child(Button::new(WIZARD_BACK_SELECTOR).label("Back").on_click(
                    cx.listener(move |wizard, _, window, cx| wizard.go_to(previous, window, cx)),
                ))
        });
        let next = match self.step {
            Step::Finalize => "Create chat",
            Step::Character | Step::Persona => "Next",
        };
        h_flex()
            .gap(GAP)
            .children(back)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .children(self.summary().map(|summary| {
                        div()
                            .debug_selector(|| WIZARD_SUMMARY_SELECTOR.to_owned())
                            .child(summary)
                    })),
            )
            .child(
                div()
                    .debug_selector(|| WIZARD_CANCEL_SELECTOR.to_owned())
                    .child(
                        Button::new(WIZARD_CANCEL_SELECTOR)
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| {
                                window
                                    .dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
                            }),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| WIZARD_NEXT_SELECTOR.to_owned())
                    .child(
                        Button::new(WIZARD_NEXT_SELECTOR)
                            .primary()
                            .label(next)
                            .disabled(!self.can_advance())
                            .on_click(cx.listener(|wizard, _, window, cx| {
                                wizard.advance(window, cx);
                            })),
                    ),
            )
    }
}

impl Render for NewChatWizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Size { width, height } = dialog_size(size(DIALOG_WIDTH, DIALOG_MAX_HEIGHT), window, cx);
        let content_width = width - (DIALOG_BORDER + PADDING) * 2.;
        let step = self.step;
        v_flex()
            .id("new-chat-wizard")
            .debug_selector(|| NEW_CHAT_WIZARD_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label("New chat")
            .key_context(NEW_CHAT_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|wizard, _: &NextStep, window, cx| {
                wizard.advance(window, cx);
            }))
            .on_action(cx.listener(|wizard, _: &FocusFilter, window, cx| {
                if wizard.step == Step::Character {
                    window.focus(&wizard.character.filter_focus(cx), cx);
                } else {
                    cx.propagate();
                }
            }))
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .p(PADDING)
            .gap(GAP)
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
                    .child(self.body(content_width, window, cx)),
            )
            .children(self.error().map(|error| {
                div()
                    .id("new-chat-error")
                    .debug_selector(|| WIZARD_ERROR_SELECTOR.to_owned())
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.to_owned())
            }))
            .child(self.footer(cx))
    }
}
