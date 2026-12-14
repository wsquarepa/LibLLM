//! The new-chat wizard: a modal that starts a chat in three steps, which choose the characters, a
//! persona, and a sampling preset with, for a group of two or more characters, its settings.
//!
//! The view owns what it displays and the choices made so far, and reports what it needs as a
//! `WizardEvent`. [`AppView`](crate::app_view::AppView) reads what it offers, opens it in a dialog
//! and stores the chat.

mod character_step;
mod finalize_step;
mod persona_step;

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{LibraryEntry, PersonaEntry};
use adamantine_app::data_operation::DataOperations;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::persona::PersonaId;
use adamantine_core::sampling::SamplingPreset;
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Image, Pixels,
    Render, Role, SharedString, Size, Subscription, Window, actions, div, prelude::*, px, size,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::InputState;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use uuid::Uuid;

use self::character_step::CharacterStep;
use self::finalize_step::{FinalizeStep, Subject};
pub use self::persona_step::PersonaPick;
use self::persona_step::PersonaStep;
pub(crate) use self::persona_step::missing_default_persona;
use crate::copy_feedback::Confirmation;
use crate::detail_panel::{self, CodeCopy, CopiedBlock, IdentityShape};
use crate::dialog_controls::{
    DIALOG_BORDER, ErrorLine, close_button, dialog_size, labelled_button, search_field,
};
use crate::keyboard::NEW_CHAT_CONTEXT;
use crate::library::{FocusFilter, GRID_RING, NO_DESCRIPTION, PictureRequest, written};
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
/// The panel beside a step's grid.
const DETAIL_WIDTH: Pixels = px(280.);
const DETAIL_IDENTITY: IdentityShape = IdentityShape {
    picture_width: px(48.),
    picture_radius: px(10.),
    gap: px(10.),
    line_gap: px(0.),
};
/// The smallest the modal is drawn; it grows with the window and shrinks to fit a smaller one.
pub(crate) const DIALOG_MINIMUM_SIZE: Size<Pixels> = size(px(780.), px(540.));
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

/// What the wizard offers, as stored.
pub(crate) struct NewChatOffer {
    /// The characters as the grid lists them.
    pub(crate) characters: Vec<LibraryEntry<CharacterId>>,
    /// Why a character's card cannot be read, for each one that cannot.
    pub(crate) unreadable: HashMap<CharacterId, String>,
    pub(crate) personas: Vec<PersonaEntry>,
    /// The same personas with their descriptions.
    pub(crate) persona_entries: Vec<LibraryEntry<PersonaId>>,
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
    Group {
        /// In cast order.
        members: Vec<CharacterId>,
        /// By member name.
        talkativeness: HashMap<String, f32>,
        chat_mode: ChatMode,
        scenario: String,
    },
}

pub(crate) enum WizardEvent {
    /// Answered by closing the wizard and opening a session without a character.
    StartWithoutCharacter,
    /// Answered, as [`Self::CreateCharacter`] is, by [`NewChatWizard::list_characters`].
    ImportCharacter,
    CreateCharacter,
    LoadPictures(Vec<PictureRequest>),
    /// Whether these characters can make a group. Answered by [`NewChatWizard::cast_checked`].
    CheckCast(Vec<CharacterId>),
    /// Answered by closing the wizard, or by [`NewChatWizard::fail`].
    Create(ChosenChat),
    /// Answered by [`NewChatWizard::preset_saved`] once the editor saves a new preset.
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
    offer: NewChatOffer,
    character: CharacterStep,
    persona: PersonaStep,
    finalize: FinalizeStep,
    /// Whether an import can start, which waits for any running data operation.
    data_operations: DataOperations,
    /// Why the last attempt to pick a card did nothing.
    note: Option<SharedString>,
    /// Why the last attempt to store the chat failed.
    failure: Option<SharedString>,
    /// Whether the chat asked for is being stored. The choices it is made of take no input until
    /// then: the wizard closes, or [`Self::fail`] hands them back.
    creating: bool,
    /// The code block Copy in a detail panel that confirms the last copy, while it does.
    code_copied: Option<Confirmation<CopiedBlock>>,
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
        persona_pictures: HashMap<PersonaId, Arc<Image>>,
        default_persona: Option<PersonaId>,
        data_operations: DataOperations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut persona = PersonaStep::new(default_persona, window, cx);
        persona.load(&offer.personas, persona_pictures);
        let mut finalize = FinalizeStep::new(window, cx);
        finalize.load(&offer.presets, window, cx);
        let mut wizard = Self {
            step: Step::Character,
            offer,
            character: CharacterStep::new(window, cx),
            persona,
            finalize,
            data_operations,
            note: None,
            failure: None,
            creating: false,
            code_copied: None,
            focus: cx.focus_handle(),
        };
        wizard.refilter(cx);
        wizard.describe_persona(cx);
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

    /// Lists `presets`, which the preset just saved under `id` is among, and chooses it.
    pub(crate) fn preset_saved(
        &mut self,
        presets: &[SamplingPreset],
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finalize.choose_saved(presets, id, window, cx);
        cx.notify();
    }

    /// The Copy over the code blocks of a step's detail panel.
    fn code_copy(&self, cx: &Context<Self>) -> CodeCopy {
        CodeCopy::new(
            self.code_copied.as_ref(),
            |wizard| &mut wizard.code_copied,
            cx,
        )
    }

    /// Why the last attempt to pick a card did nothing.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The About text the detail panel shows for the card it describes.
    pub fn about(&self) -> Option<String> {
        let about = match self.step {
            Step::Character => self.described_character().map(|entry| &entry.about),
            Step::Persona => self.described_persona_entry().map(|entry| &entry.about),
            Step::Finalize => None,
        };
        about.map(|about| {
            written(about.as_deref())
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

    /// The words that announce the current step.
    pub fn announcement(&self) -> String {
        self.step.announcement()
    }

    /// The error shown in the footer: why the chat could not be stored, or else on the character step,
    /// why the characters cannot make a group, and on the persona step, why the default persona
    /// is not preselected.
    pub fn error(&self) -> Option<&str> {
        self.failure.as_deref().or_else(|| match self.step {
            Step::Character => self.character.problem(),
            Step::Persona => self.persona.problem(),
            Step::Finalize => None,
        })
    }

    /// The footer's account of the step: how many characters are selected, which persona is, or
    /// on the last step what finishing creates. A step with nothing chosen says what to do.
    pub fn summary(&self) -> Option<String> {
        match self.step {
            Step::Character if self.offer.characters.is_empty() => Some(NO_CHARACTERS.to_owned()),
            Step::Character => Some(match self.chosen_characters().len() {
                0 => CHOOSE_A_CHARACTER.to_owned(),
                1 => "1 character selected".to_owned(),
                count => format!("{count} characters selected"),
            }),
            Step::Persona => Some(match self.persona() {
                PersonaPick::Undecided => CHOOSE_A_PERSONA.to_owned(),
                PersonaPick::Without => persona_step::WITHOUT_LABEL.to_owned(),
                PersonaPick::Persona(_) => self.persona.chosen_name(self.personas())?.to_owned(),
            }),
            Step::Finalize => {
                let persona = self.persona.chosen_name(self.personas());
                Some(finalize_step::summary(self.subject()?, persona))
            }
        }
    }

    /// Who the last step says the chat is with.
    fn subject(&self) -> Option<Subject<'_>> {
        match self.chosen_entries().as_slice() {
            [] => None,
            [character] => Some(Subject::Character(&character.name)),
            members => Some(Subject::Group {
                members: members.len(),
            }),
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

    fn personas(&self) -> &[PersonaEntry] {
        &self.offer.personas
    }

    /// The control the current step starts on.
    pub(crate) fn step_focus(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Character if self.offer.characters.is_empty() => {
                self.character.without_character_focus()
            }
            Step::Character => self.character.filter_focus(cx),
            Step::Persona => self.persona.filter_focus(cx),
            Step::Finalize => self.finalize_focus(cx),
        }
    }

    fn go_to(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.failure = None;
        self.note = None;
        match step {
            Step::Character => self.drop_deleted_choices(cx),
            Step::Persona => {}
            Step::Finalize => self.prepare_finalize(cx),
        }
        window.focus(&self.step_focus(cx), cx);
        cx.notify();
    }

    fn can_advance(&self) -> bool {
        match self.step {
            Step::Character => self.character.cast_passed(),
            Step::Persona => *self.persona() != PersonaPick::Undecided,
            Step::Finalize => !self.creating,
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
        let cast = match self.chosen_characters() {
            [] => return,
            [character] => ChosenCast::Character(character.clone()),
            members => {
                let group = self.group_settings().read(cx);
                ChosenCast::Group {
                    members: members.to_vec(),
                    talkativeness: group.talkativeness(),
                    chat_mode: group.chat_mode(),
                    scenario: group.scenario(cx),
                }
            }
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

    fn body(&self, width: Pixels, window: &Window, cx: &Context<Self>) -> AnyElement {
        match self.step {
            Step::Character if self.offer.characters.is_empty() => {
                self.no_characters_body(cx).into_any_element()
            }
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
                let persona = self.persona.chosen_name(self.personas());
                let summary = finalize_step::styled_summary(self.subject()?, persona, cx);
                Some(summary.into_any_element())
            }
        }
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
                (Some(reason), _) => footer.child(ErrorLine {
                    selector: WIZARD_ERROR_SELECTOR,
                    details_selector: WIZARD_ERROR_DETAILS_SELECTOR,
                    title: TITLE,
                    reason: reason.to_owned().into(),
                    report: reason.to_owned().into(),
                }),
                // The persona's name sits beside the button that moves on with it.
                (None, Step::Persona) => footer.child(spacer).children(summary),
                (None, Step::Character | Step::Finalize) => footer.children(summary).child(spacer),
            })
            .child(next)
    }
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

/// The grey panel beside a step's grid with `contents` in it.
fn side_panel(id: SharedString, contents: Vec<AnyElement>, cx: &App) -> Div {
    detail_panel::column(DETAIL_WIDTH, cx)
        .debug_selector(|| WIZARD_DETAIL_SELECTOR.to_owned())
        .child(detail_panel::scrolled(id, contents))
}

/// The width to draw a step's grid at, in a dialog whose content is `width` wide. The grid's
/// focus ring reserves space on each side, which a negative margin gives back so the cards line
/// up with the filter.
fn picker_grid_width(width: Pixels) -> Pixels {
    (width - DETAIL_WIDTH - PICKER_PADDING * 2. + GRID_RING * 2.).max(px(0.))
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
    div()
        .debug_selector(|| WIZARD_FILTER_SELECTOR.to_owned())
        .flex_shrink_0()
        .child(search_field(filter, label, cx))
}

impl Render for NewChatWizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Size { width, height } = dialog_size(DIALOG_MINIMUM_SIZE, window, cx);
        let content_width = width - DIALOG_BORDER * 2.;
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
                    .child(self.body(content_width, window, cx))
                    .when(self.creating, |step| {
                        step.child(div().absolute().inset_0().occlude())
                    }),
            )
            .child(self.footer(cx))
    }
}
