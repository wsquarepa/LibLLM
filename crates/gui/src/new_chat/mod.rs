//! The new-chat wizard: a modal that starts a chat in three steps, which choose a character, a
//! persona and a sampling preset.
//!
//! The view owns what it displays and the choices made so far, and reports what it needs as a
//! `WizardEvent`. [`AppView`](crate::app_view::AppView) opens it in a dialog, reads what it
//! offers and stores the chat.

mod character_step;
mod detail_panel;
mod finalize_step;
mod persona_step;

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{CharacterEntry, LibraryEntry, PersonaEntry};
use adamantine_core::sampling::SamplingPreset;
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Image, Pixels,
    Render, Role, SharedString, Size, Subscription, Window, actions, div, prelude::*, px, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};
use uuid::Uuid;

use self::character_step::CharacterStep;
use self::finalize_step::FinalizeStep;
pub use self::persona_step::PersonaPick;
use self::persona_step::PersonaStep;
pub(crate) use self::persona_step::missing_default_persona;
use crate::keyboard::NEW_CHAT_CONTEXT;
use crate::library::{
    CardGridHost as _, FocusFilter, GRID_RING, NO_DESCRIPTION, PictureRequest, dialog_size, written,
};
use crate::theme::type_scale::{HEADING_SIZE, SECTION_LABEL_SIZE, SUPPORTING_SIZE};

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
pub const WIZARD_SUMMARY_SELECTOR: &str = "new-chat-summary";
pub const WIZARD_FIRST_MESSAGE_SELECTOR: &str = "new-chat-first-message";
pub const WIZARD_PRESET_SELECTOR: &str = "new-chat-preset";

/// The modal's preferred size; it shrinks to fit the window.
pub(crate) const DIALOG_WIDTH: Pixels = px(780.);
const DIALOG_HEIGHT: Pixels = px(540.);
/// The dialog surface's border, on each side.
const DIALOG_BORDER: Pixels = px(1.);
/// Inside the header and footer, left and right.
const BAR_PADDING_X: Pixels = px(16.);
/// Inside the header and footer, above and below.
const BAR_PADDING_Y: Pixels = px(12.);
/// Between the items of the header and the footer.
const BAR_GAP: Pixels = px(8.);
/// Around the grid and its filter, and between them.
const PICKER_PADDING: Pixels = px(16.);
const PICKER_GAP: Pixels = px(12.);
const CARD_WIDTH: Pixels = px(104.);
const CONTROL_SIZE: Pixels = px(32.);
const CLOSE_ICON_SIZE: Pixels = px(16.);
const BUTTON_PADDING: Pixels = px(12.);
const BUTTON_GAP: Pixels = px(6.);
const CONTROL_ICON_SIZE: Pixels = px(14.);

const ONE_CHARACTER_SELECTED: &str = "1 character selected";
const CHOOSE_A_CHARACTER: &str = "Choose a character to continue";
const CHOOSE_A_PERSONA: &str = "Choose a persona to continue";

actions!(new_chat, [NextStep]);

/// Names a character's card so headless tests can click it.
pub fn new_chat_card_selector(slug: &str) -> String {
    format!("new-chat-character-{slug}")
}

/// Names a persona's card (`None` for "no persona") so headless tests can click it.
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
    /// The same personas with their descriptions.
    pub(crate) persona_entries: Vec<LibraryEntry>,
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
    /// `None` while the offer is being read.
    offer: Option<Result<NewChatOffer, String>>,
    character: CharacterStep,
    persona: PersonaStep,
    finalize: FinalizeStep,
    /// Why the last attempt to pick a card did nothing.
    note: Option<SharedString>,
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
            persona: PersonaStep::new(default_persona, window, cx),
            finalize: FinalizeStep::new(window, cx),
            note: None,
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
        self.describe_persona(cx);
    }

    /// Why the last attempt to pick a card did nothing.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The About text the detail panel shows for the card it describes.
    pub fn about(&self) -> Option<String> {
        let entry = match self.step {
            Step::Character => self.cursor_card(),
            Step::Persona => self.described_persona_entry(),
            Step::Finalize => None,
        };
        entry.map(|entry| {
            written(entry.about.as_deref())
                .unwrap_or(NO_DESCRIPTION)
                .to_owned()
        })
    }

    /// The detail panel's markdown as its views render it, top to bottom: the markup is gone,
    /// and what it stands for is laid out as text.
    pub fn detail_rendered_text(&self, cx: &App) -> Vec<String> {
        let text = match self.step {
            Step::Character => self.character.detail_text(),
            Step::Persona => self.persona.detail_text(),
            Step::Finalize => return Vec::new(),
        };
        [&text.about, &text.first_message]
            .into_iter()
            .flatten()
            .map(|view| view.read(cx).rendered_text().as_str().trim_end().to_owned())
            .collect()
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

    /// The footer's account of the step: how many characters are selected, which persona is, or
    /// on the last step what finishing creates. A step with nothing chosen says what to do.
    pub fn summary(&self) -> Option<String> {
        match self.step {
            Step::Character => Some(
                match self.chosen_character() {
                    Some(_) => ONE_CHARACTER_SELECTED,
                    None => CHOOSE_A_CHARACTER,
                }
                .to_owned(),
            ),
            Step::Persona => Some(match self.persona() {
                PersonaPick::Undecided => CHOOSE_A_PERSONA.to_owned(),
                PersonaPick::Without => persona_step::WITHOUT_LABEL.to_owned(),
                PersonaPick::Persona(_) => self.persona.chosen_name(self.personas())?.to_owned(),
            }),
            Step::Finalize => {
                let character = self.chosen_entry()?;
                let persona = self.persona.chosen_name(self.personas());
                Some(finalize_step::summary(&character.name, persona))
            }
        }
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
            Step::Persona => self.persona.filter_focus(cx),
            Step::Finalize => self.finalize.focus(cx),
        }
    }

    fn go_to(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.failure = None;
        self.note = None;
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
        let close = Button::new(WIZARD_CLOSE_SELECTOR)
            .ghost()
            .size(CONTROL_SIZE)
            .p_0()
            // The toolkit's icon slot derives its size from the theme font size.
            .child(
                Icon::new(IconName::Close)
                    .with_size(CLOSE_ICON_SIZE)
                    .text_color(cx.theme().foreground),
            )
            .accessibility_label("Close")
            .on_click(|_, window, cx| {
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

    fn body(&self, width: Pixels, window: &Window, cx: &Context<Self>) -> AnyElement {
        match self.step {
            Step::Character => self.character_body(width, window, cx).into_any_element(),
            Step::Persona => self.persona_body(width, window, cx).into_any_element(),
            Step::Finalize => self.finalize_body(cx).into_any_element(),
        }
    }

    /// [`Self::summary`] as the footer draws it.
    fn summary_element(&self, cx: &App) -> Option<AnyElement> {
        match self.step {
            Step::Character | Step::Persona => {
                Some(SharedString::from(self.summary()?).into_any_element())
            }
            Step::Finalize => {
                let character = &self.chosen_entry()?.name;
                let persona = self.persona.chosen_name(self.personas());
                Some(finalize_step::styled_summary(character, persona, cx).into_any_element())
            }
        }
    }

    fn footer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let back = self.step.previous().map(|previous| {
            div()
                .debug_selector(|| WIZARD_BACK_SELECTOR.to_owned())
                .child(
                    footer_button(
                        WIZARD_BACK_SELECTOR,
                        Some(IconName::ArrowLeft),
                        "Back",
                        None,
                    )
                    .ghost()
                    .on_click(cx.listener(move |wizard, _, window, cx| {
                        wizard.go_to(previous, window, cx);
                    })),
                )
        });
        let (leading, label, trailing) = match self.step {
            Step::Finalize => (Some(IconName::Check), "Create chat", None),
            Step::Character | Step::Persona => (None, "Next", Some(IconName::ArrowRight)),
        };
        let next = div()
            .debug_selector(|| WIZARD_NEXT_SELECTOR.to_owned())
            .child(
                footer_button(WIZARD_NEXT_SELECTOR, leading, label, trailing)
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
            .map(|footer| match self.step {
                // The persona's name sits beside the button that moves on with it.
                Step::Persona => footer.child(spacer).children(summary),
                Step::Character | Step::Finalize => footer.children(summary).child(spacer),
            })
            .child(next)
    }
}

/// A footer button with its label between an optional icon on either side.
fn footer_button(
    id: &'static str,
    leading: Option<IconName>,
    label: &'static str,
    trailing: Option<IconName>,
) -> Button {
    let icon = |name: IconName| Icon::new(name).with_size(CONTROL_ICON_SIZE);
    Button::new(id)
        .h(CONTROL_SIZE)
        .px(BUTTON_PADDING)
        .accessibility_label(label)
        .child(
            h_flex()
                .gap(BUTTON_GAP)
                .text_base()
                .font_medium()
                .children(leading.map(icon))
                .child(label)
                .children(trailing.map(icon)),
        )
}

/// Runs `entered` when the keyboard brings the focus to `grid`, which is when a grid places its
/// cursor. A mouse press places the cursor by clicking a card.
fn on_keyboard_focus(
    grid: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<NewChatWizard>,
    entered: fn(&mut NewChatWizard, &mut Context<NewChatWizard>),
) -> Subscription {
    cx.on_focus(grid, window, move |_, window, cx| {
        if window.last_input_was_keyboard() {
            // Focus listeners run while the window is drawing, when GPUI drops a notification.
            cx.defer_in(window, move |wizard, _, cx| entered(wizard, cx));
        }
    })
}

/// A label heading a section. `text` is written as it is shown, in capitals.
fn section_label(text: &'static str, cx: &App) -> Div {
    div()
        .text_size(SECTION_LABEL_SIZE)
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// The width to draw a step's grid at, in a dialog whose content is `width` wide. The grid's
/// focus ring reserves space on each side, which a negative margin gives back so the cards line
/// up with the filter.
fn picker_grid_width(width: Pixels) -> Pixels {
    (width - detail_panel::WIDTH - PICKER_PADDING * 2. + GRID_RING * 2.).max(px(0.))
}

/// Why a pick did nothing, under a step's grid.
fn picker_note(note: Option<SharedString>, cx: &App) -> Option<impl IntoElement + use<>> {
    note.map(|note| {
        div()
            .id("new-chat-note")
            .debug_selector(|| WIZARD_NOTE_SELECTOR.to_owned())
            .role(Role::Status)
            .flex_shrink_0()
            .text_size(SUPPORTING_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(note)
    })
}

/// The search field above a step's grid, named `label` for a screen reader and, in words, as its
/// placeholder.
fn filter_field(
    filter: &Entity<InputState>,
    label: &'static str,
    cx: &App,
) -> impl IntoElement + use<> {
    let search = Input::new(filter)
        .py_0()
        .text_base()
        .aria_label(label)
        .prefix(
            Icon::new(IconName::Search)
                .with_size(CONTROL_ICON_SIZE)
                .text_color(cx.theme().muted_foreground),
        );
    div()
        .debug_selector(|| WIZARD_FILTER_SELECTOR.to_owned())
        .flex_shrink_0()
        .child(gpui::Styled::h(search, CONTROL_SIZE))
}

impl Render for NewChatWizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Size { width, height } = dialog_size(size(DIALOG_WIDTH, DIALOG_HEIGHT), window, cx);
        let content_width = width - DIALOG_BORDER * 2.;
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
                if wizard.step == Step::Finalize {
                    cx.propagate();
                } else {
                    window.focus(&wizard.step_focus(cx), cx);
                }
            }))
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
                    .child(self.body(content_width, window, cx)),
            )
            .children(self.error().map(|error| {
                div()
                    .id("new-chat-error")
                    .debug_selector(|| WIZARD_ERROR_SELECTOR.to_owned())
                    .role(Role::Alert)
                    .flex_shrink_0()
                    .px(BAR_PADDING_X)
                    .pb(BAR_GAP)
                    .text_size(SUPPORTING_SIZE)
                    .text_color(cx.theme().danger)
                    .child(error.to_owned())
            }))
            .child(self.footer(cx))
    }
}
