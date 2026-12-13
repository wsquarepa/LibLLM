//! The composer footer's chips: the per-session switches.
//!
//! Each chip shows the current choice and opens a menu of the choices. The view owns
//! what it displays and reports the user's pick as a [`ChipEvent`].
//! [`AppView`](crate::app_view::AppView) stores the change and calls [`ComposerChips::show`]
//! with what is now on record, so a refused change snaps back.

mod cast;
mod menu;
mod note;
mod prompt;
mod roles;
mod sampling;
mod world_books;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::{CharacterEntry, PersonaEntry};
use adamantine_app::prompt::Activation;
use adamantine_app::session_prompt::PromptChoices;
use adamantine_app::worldbooks::SessionBook;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::persona::PersonaId;
use gpui::{
    Anchor, AnyElement, App, Context, Div, EventEmitter, FocusHandle, Image,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, deferred, div,
    prelude::FluentBuilder as _, px,
};

use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Escape;
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use uuid::Uuid;

use self::cast::CastRow;
pub use self::cast::{
    CAST_EDIT_GROUP_SELECTOR, cast_member_selector, cast_next_likely_selector,
    cast_speaking_selector,
};
use self::menu::{Check, MenuRow, MenuState, MenuView, RowInfo};
use self::note::{NoteEditor, NoteSection};
pub use self::note::{
    PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR, PROMPT_CARD_NOTE_SELECTOR,
    PROMPT_DEPTH_ERROR_SELECTOR, PROMPT_DEPTH_SELECTOR, PROMPT_EACH_SPEAKER_NOTE,
    PROMPT_NOTE_EXPAND_SELECTOR, PROMPT_NOTE_SELECTOR, PROMPT_PIN_SELECTOR,
};
pub use self::prompt::{
    PROMPT_CARD_LINE_SELECTOR, PROMPT_DUPLICATE_SELECTOR, PROMPT_EDIT_CHARACTER_SELECTOR,
    PROMPT_EDIT_SELECTOR, PROMPT_FOOTER_SELECTOR, PROMPT_NEW_SELECTOR, prompt_option_selector,
};
pub use self::roles::{CHARACTER_NEW_SELECTOR, character_edit_selector};
pub(crate) use self::roles::{EditChoice, NewChoice};
pub(crate) use self::sampling::summary as sampling_summary;
pub(crate) use self::sampling::{DuplicatePreset, EditPreset, NewPreset};
pub use self::sampling::{
    SAMPLING_NEW_SELECTOR, SamplingChoices, sampling_duplicate_selector, sampling_edit_selector,
    sampling_option_selector,
};
pub use self::world_books::{
    ACTIVE_ENTRIES_SELECTOR, WORLD_BOOK_NEW_SELECTOR, active_entry_open_selector,
    world_book_all_chats_selector, world_book_edit_selector, world_book_option_selector,
};
use crate::feedback_line::{Tone, feedback_line};
use crate::portrait::{PortraitId, portrait};
use crate::theme::type_scale::SECONDARY_SIZE;

pub const CHARACTER_CHIP_SELECTOR: &str = "character-chip";
pub const PERSONA_CHIP_SELECTOR: &str = "persona-chip";
pub const SAMPLING_CHIP_SELECTOR: &str = "sampling-chip";
const ERROR_SELECTOR: &str = "composer-chips-error";
pub const PROMPT_CHIP_SELECTOR: &str = "prompt-chip";
pub const WORLD_BOOKS_CHIP_SELECTOR: &str = "world-books-chip";
/// Names the open menu's surface.
pub const CHIP_MENU_SELECTOR: &str = "chip-menu";
/// Names the check of the checked row of the open menu.
pub const CHECKED_CHOICE_SELECTOR: &str = "chip-menu-checked-choice";

/// The chip label for a chosen character or persona that is not among the choices and whose name
/// could not be read.
const UNREADABLE_NAME: &str = "Unreadable name";
const DELETED_CHARACTER: &str = "Deleted character";
/// Why the Character chip opens no menu while the chat's character exists.
const CHARACTER_LOCKED: &str = "A chat keeps the character it was created with";
/// What the Character chip's menu is headed with in a group.
const CAST_HEADING: &str = "CAST";
/// Why the Persona chip opens no menu.
const PERSONA_LOCKED: &str = "A chat keeps the persona it was created with";
const NO_OPEN_CHAT: &str = "No session is open";
const CHOICES_UNLISTED: &str = "The characters and personas cannot be listed";
const PRESETS_UNLISTED: &str = "The sampling presets cannot be listed";
const PROMPTS_UNLISTED: &str = "The system prompts cannot be listed";
const PROMPTS_LOADING: &str = "The system prompts are loading";
const NO_SYSTEM_PROMPT: &str = "No system prompt";
const NO_SAMPLING_PRESET: &str = "No sampling preset";
const WORLD_BOOKS_UNLISTED: &str = "The World books cannot be listed";
const WORLD_BOOKS_LOADING: &str = "The World books are loading";
/// The gap between a chip and the menu that opens above it.
const MENU_OFFSET: Pixels = px(9.);
/// The toolkit's popover keeps this far inside the window, moving over its trigger if it must.
const POPOVER_WINDOW_MARGIN: Pixels = px(8.);
const NAME_LINE_HEIGHT: Pixels = px(19.);
const SECOND_LINE_HEIGHT: Pixels = px(16.);
const TEXT_LINES_GAP: Pixels = px(1.);
const MENU_PORTRAIT_WIDTH: Pixels = px(24.);
const CHIPS_GAP: Pixels = px(4.);
const CHIP_HEIGHT: Pixels = px(28.);
const CHIP_RADIUS: Pixels = px(8.);
const CHIP_PADDING_X: Pixels = px(8.);
const CHIP_CONTENT_GAP: Pixels = px(6.);
const CHIP_ICON_SIZE: Pixels = px(16.);
const CHIP_CHEVRON_SIZE: Pixels = px(12.);
const CHIP_LABEL_OPACITY: f32 = 0.85;
/// A longer label is cut short, so that every chip fits beside Send in the narrowest chat.
const CHIP_LABEL_MAX_WIDTH: Pixels = px(168.);

/// Names a character menu entry (`None` for "no character") so headless tests can click it.
pub fn character_option_selector(id: Option<Uuid>) -> String {
    id.map_or_else(
        || "character-option-none".to_owned(),
        |id| format!("character-option-{id}"),
    )
}

/// Names a chip's chevron, which points up while the chip's menu is open.
pub fn chip_chevron_selector(kind: ChipKind, open: bool) -> String {
    let direction = if open { "up" } else { "down" };
    format!("{}-chevron-{direction}", kind.selector())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipKind {
    Character,
    Persona,
    Sampling,
    WorldBooks,
    Prompt,
}

impl ChipKind {
    /// The chips left to right, which is also their Tab order.
    const ALL: [ChipKind; 5] = [
        ChipKind::Character,
        ChipKind::Persona,
        ChipKind::Sampling,
        ChipKind::WorldBooks,
        ChipKind::Prompt,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Persona => "Persona",
            Self::Sampling => "Sampling preset",
            Self::WorldBooks => "World books",
            Self::Prompt => "Prompt",
        }
    }

    /// What the open menu is headed with.
    fn heading(self) -> String {
        match self {
            Self::WorldBooks => "WORLD BOOKS IN THIS CHAT".to_owned(),
            Self::Character | Self::Persona | Self::Sampling | Self::Prompt => {
                self.title().to_uppercase()
            }
        }
    }

    /// Whether the menu picks any number of its rows, and so stays open when one is picked.
    fn multi_select(self) -> bool {
        self == Self::WorldBooks
    }

    fn role(self) -> Option<RoleKind> {
        match self {
            Self::Character => Some(RoleKind::Character),
            Self::Persona => Some(RoleKind::Persona),
            Self::Sampling | Self::WorldBooks | Self::Prompt => None,
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Character => CHARACTER_CHIP_SELECTOR,
            Self::Persona => PERSONA_CHIP_SELECTOR,
            Self::Sampling => SAMPLING_CHIP_SELECTOR,
            Self::WorldBooks => WORLD_BOOKS_CHIP_SELECTOR,
            Self::Prompt => PROMPT_CHIP_SELECTOR,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Character => IconName::UserRound,
            Self::Persona => IconName::Users,
            Self::Sampling => IconName::SlidersHorizontal,
            Self::WorldBooks => IconName::BookOpen,
            Self::Prompt => IconName::FileText,
        }
    }

    /// The sampling presets and system prompts are few enough to go without a filter.
    fn filter_placeholder(self) -> Option<&'static str> {
        match self {
            Self::Character => Some("Filter characters"),
            Self::Sampling | Self::Persona | Self::Prompt => None,
            Self::WorldBooks => Some("Filter World books"),
        }
    }
}

/// A character or a persona, which a session takes or goes without.
#[derive(Clone, Copy)]
enum RoleKind {
    Character,
    Persona,
}

impl RoleKind {
    /// The chip's label when the session goes without one.
    fn nothing_chosen(self) -> &'static str {
        match self {
            Self::Character => "No character",
            Self::Persona => "No persona",
        }
    }
}

/// A row of the Character or Persona chip's menu: a stored character or persona, or `None` for
/// going without one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RoleChoice {
    Character(Option<CharacterId>),
    Persona(Option<PersonaId>),
}

impl RoleChoice {
    /// The stored character or persona, unless it is going without one.
    fn stored(&self) -> Option<PortraitId> {
        match self {
            Self::Character(id) => id.clone().map(PortraitId::Character),
            Self::Persona(id) => id.clone().map(PortraitId::Persona),
        }
    }

    fn option_selector(&self) -> String {
        match self {
            Self::Character(id) => character_option_selector(id.as_ref().map(CharacterId::uuid)),
            Self::Persona(id) => id.as_ref().map_or_else(
                || "persona-option-none".to_owned(),
                |id| format!("persona-option-{}", id.uuid()),
            ),
        }
    }

    /// What picking the row reports, or `None` for a row that cannot be picked: a chat takes a
    /// character only in place of a deleted one and keeps its persona.
    fn event(self) -> Option<ChipEvent> {
        match self {
            Self::Character(id) => id.map(ChipEvent::Character),
            Self::Persona(_) => None,
        }
    }
}

/// What the user asked of a chip: a choice, or to manage the sampling presets, the system prompts
/// or the character themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChipEvent {
    /// The live character that takes the place of the open chat's deleted one.
    Character(CharacterId),
    SamplingPreset(Uuid),
    EditSamplingPreset(Uuid),
    DuplicateSamplingPreset(Uuid),
    NewSamplingPreset,
    SystemPrompt(Uuid),
    EditSystemPrompt(Uuid),
    DuplicateSystemPrompt(Uuid),
    NewSystemPrompt,
    /// The author's note, whose text is empty for none, to store for the session `session_id`,
    /// which is the one the menu was opened for even when another is open by now.
    AuthorNote {
        session_id: String,
        note: AuthorNote,
    },
    /// The editor of the stored character, from its row in the Character chip's menu or from
    /// the card line or card note of a Prompt menu, which name the card read for its session.
    EditStoredCharacter(CharacterId),
    /// The editor of a new, unsaved character, from the Character chip's menu.
    NewCharacter,
    /// The Edit group… dialog of the open group, from the Cast menu.
    EditGroup,
    /// The open session attaches the World book itself, or stops.
    WorldBook {
        id: Uuid,
        attached: bool,
    },
    EditWorldBook(Uuid),
    NewWorldBook,
    /// The editor of the book, at the entry in that position of its list.
    OpenActiveEntry {
        book: Uuid,
        entry: usize,
    },
}

/// The character or persona on record for the open session, if any, and its stored name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChosenRole<Id> {
    pub id: Option<Id>,
    /// The name stored for `id`, when it could be read. It labels the chip when the character or
    /// persona is not among the choices.
    pub name: Option<String>,
}

impl<Id> Default for ChosenRole<Id> {
    fn default() -> Self {
        Self {
            id: None,
            name: None,
        }
    }
}

/// The character and persona on record for the open session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chosen {
    pub character: ChosenRole<CharacterId>,
    pub persona: ChosenRole<PersonaId>,
    /// The cast of a group chat, which has characters but no single `character`; `None` for a
    /// session that is not a group.
    pub group: Option<ChosenGroup>,
    /// Whether every character of the session is a deleted character, which the chip names
    /// instead of any of them.
    pub deleted: bool,
}

/// Where a group's turn chain is, which the Cast menu marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChainTurn {
    /// No chain runs, so the menu marks the member predicted to speak next.
    #[default]
    Idle,
    /// A chain runs, and `speaking` is the member whose reply is streaming in, none between two
    /// replies. The menu marks no member "Next likely": the prediction is made for a chain's
    /// start and knows nothing of who has spoken in this one.
    Running { speaking: Option<CharacterId> },
}

/// A group's cast and how it takes turns, as the Cast menu shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct ChosenGroup {
    /// In cast order.
    pub cast: Vec<CastMember>,
    pub chat_mode: ChatMode,
    /// The member the speaker mode would most likely choose next; `None` in Directed mode and
    /// when no member is eligible.
    pub next_likely: Option<CharacterId>,
}

/// A member of a group's cast.
#[derive(Clone, Debug, PartialEq)]
pub struct CastMember {
    pub id: CharacterId,
    /// The name stored for the member.
    pub name: String,
    pub talkativeness: f32,
}

impl Chosen {
    fn choice(&self, kind: RoleKind) -> RoleChoice {
        match kind {
            RoleKind::Character => RoleChoice::Character(self.character.id.clone()),
            RoleKind::Persona => RoleChoice::Persona(self.persona.id.clone()),
        }
    }

    fn name(&self, kind: RoleKind) -> Option<&str> {
        match kind {
            RoleKind::Character => self.character.name.as_deref(),
            RoleKind::Persona => self.persona.name.as_deref(),
        }
    }
}

/// The stored pictures of the choices. A choice without one draws a monogram.
#[derive(Default)]
pub struct RolePictures {
    pub characters: HashMap<CharacterId, Arc<Image>>,
    pub personas: HashMap<PersonaId, Arc<Image>>,
}

#[derive(Clone)]
struct Choice {
    id: RoleChoice,
    label: SharedString,
    picture: Option<Arc<Image>>,
    /// Why the entry cannot be chosen, when it cannot.
    problem: Option<SharedString>,
}

impl Choice {
    fn info(&self) -> RowInfo {
        RowInfo::new(self.label.clone(), self.problem.is_none())
    }
}

/// The Prompt chip's prompts, as far as they are read.
enum PromptState {
    /// The open session's prompts are being read, or no session is open, which the label tells
    /// apart. The chip shows its icon alone.
    Loading,
    Loaded {
        /// The session the prompts and the note were read for.
        session_id: String,
        choices: Box<PromptChoices>,
    },
    /// They could not be read, which the chips' error says.
    Failed,
}

/// The World books as the open session sees them, as far as they are read.
enum WorldBooksState {
    /// The open session's books are being read, or no session was opened yet.
    Loading,
    /// Every stored book.
    Loaded(Vec<SessionBook>),
    /// They could not be read, which the chips' error says.
    Failed,
}

/// A note handed over to be stored that the Prompt chip's listing may not show yet, which a
/// Prompt menu opened for its session starts from.
struct PendingNote {
    session_id: String,
    note: AuthorNote,
    /// Whether storing it failed, so that the menu hands it over again.
    failed: bool,
}

/// The menu on screen.
struct OpenMenu {
    kind: ChipKind,
    state: MenuState,
    /// What the user is editing in a Prompt menu.
    note: Option<NoteEditor>,
}

/// What put the message shown under the chips. The readings behind the chips land in any order,
/// so each one clears only the message it put there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrorSource {
    /// The characters and personas could not be listed.
    Roles,
    Sampling,
    Prompt,
    WorldBooks,
    /// A change asked for from a chip was refused.
    Change,
}

#[derive(Clone)]
struct ChipError {
    source: ErrorSource,
    message: SharedString,
}

pub struct ComposerChips {
    character_focus: FocusHandle,
    persona_focus: FocusHandle,
    sampling_focus: FocusHandle,
    world_books_focus: FocusHandle,
    prompt_focus: FocusHandle,
    characters: Vec<CharacterEntry>,
    personas: Vec<PersonaEntry>,
    pictures: RolePictures,
    /// `None` while no session is open, which leaves the chips disabled.
    chosen: Option<Chosen>,
    /// Where the open group's turn chain is, which the Cast menu marks.
    chain: ChainTurn,
    /// Set when the characters and personas could not be listed, which disables their chips.
    unavailable: bool,
    /// `None` when the presets could not be listed, which disables the Sampling preset chip.
    sampling: Option<SamplingChoices>,
    world_books: WorldBooksState,
    /// The open session's Active entries, in injection order.
    active: Vec<Activation>,
    prompt: PromptState,
    pending_note: Option<PendingNote>,
    error: Option<ChipError>,
    menu: Option<OpenMenu>,
    /// Where each chip was last drawn, in the order of [`ChipKind::ALL`]. A menu is no taller
    /// than the room above its chip.
    chip_tops: [Rc<Cell<Option<Pixels>>>; ChipKind::ALL.len()],
}

impl EventEmitter<ChipEvent> for ComposerChips {}

impl ComposerChips {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            character_focus: cx.focus_handle(),
            persona_focus: cx.focus_handle(),
            sampling_focus: cx.focus_handle(),
            world_books_focus: cx.focus_handle(),
            prompt_focus: cx.focus_handle(),
            characters: Vec::new(),
            personas: Vec::new(),
            pictures: RolePictures::default(),
            chosen: None,
            chain: ChainTurn::Idle,
            unavailable: false,
            sampling: Some(SamplingChoices::default()),
            world_books: WorldBooksState::Loading,
            active: Vec::new(),
            prompt: PromptState::Loading,
            pending_note: None,
            error: None,
            menu: None,
            chip_tops: Default::default(),
        }
    }

    pub fn chip_focused(&self, kind: ChipKind, window: &Window) -> bool {
        self.focus(kind).is_focused(window)
    }

    /// The chip whose menu is open.
    pub fn open_menu_kind(&self) -> Option<ChipKind> {
        self.menu.as_ref().map(|menu| menu.kind)
    }

    pub fn characters(&self) -> &[CharacterEntry] {
        &self.characters
    }

    pub fn personas(&self) -> &[PersonaEntry] {
        &self.personas
    }

    pub fn picture(&self, portrait: &PortraitId) -> Option<&Arc<Image>> {
        match portrait {
            PortraitId::Character(id) => self.pictures.characters.get(id),
            PortraitId::Persona(id) => self.pictures.personas.get(id),
        }
    }

    /// The sampling presets on offer, or `None` when they could not be listed.
    pub fn sampling(&self) -> Option<&SamplingChoices> {
        self.sampling.as_ref()
    }

    /// The World books on offer, or `None` while they are read or when they could not be listed.
    pub fn world_books(&self) -> Option<&[SessionBook]> {
        match &self.world_books {
            WorldBooksState::Loaded(books) => Some(books),
            WorldBooksState::Loading | WorldBooksState::Failed => None,
        }
    }

    /// The character and persona shown as chosen, or `None` when no session is open.
    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_ref().map(|error| error.message.as_ref())
    }

    /// Follows the open group's turn chain as its events arrive.
    pub(crate) fn show_chain_turn(&mut self, turn: ChainTurn, cx: &mut Context<Self>) {
        if self.chain != turn {
            self.chain = turn;
            cx.notify();
        }
    }

    /// The open group whose cast the Character chip's menu shows: a group with a live member.
    /// A group whose members were all deleted shows the menu that replaces a deleted character.
    fn cast_menu_group(&self) -> Option<&ChosenGroup> {
        self.chosen
            .as_ref()
            .filter(|chosen| !chosen.deleted)?
            .group
            .as_ref()
    }

    /// Whether the chip's menu is the Cast menu.
    fn is_cast_menu(&self, kind: ChipKind) -> bool {
        kind == ChipKind::Character && self.cast_menu_group().is_some()
    }

    fn set_error(&mut self, source: ErrorSource, message: impl Into<SharedString>) {
        self.error = Some(ChipError {
            source,
            message: message.into(),
        });
    }

    /// Clears the message shown under the chips if one of `sources` put it there.
    fn clear_error_from(&mut self, sources: &[ErrorSource]) {
        if self
            .error
            .as_ref()
            .is_some_and(|error| sources.contains(&error.source))
        {
            self.error = None;
        }
    }

    /// The text on a chip: the choice's name, "Cast (N)" for a group of N, "Deleted character"
    /// when every character of the session was deleted, the stored name when the card or persona
    /// is not among the choices, why there is nothing to choose, or for the World books chip how
    /// many books apply and how many entries are active.
    pub fn label(&self, kind: ChipKind) -> SharedString {
        if kind == ChipKind::WorldBooks {
            if self.world_books_loading() {
                return WORLD_BOOKS_LOADING.into();
            }
            return world_books::label(self.applying_world_books(), self.active.len()).into();
        }
        let Some(role) = kind.role() else {
            if kind == ChipKind::Prompt {
                return match &self.prompt {
                    PromptState::Loading if self.chosen.is_none() => NO_SYSTEM_PROMPT.into(),
                    PromptState::Loading => PROMPTS_LOADING.into(),
                    PromptState::Failed => NO_SYSTEM_PROMPT.into(),
                    PromptState::Loaded { choices, .. } => self.linked_prompt().map_or_else(
                        || NO_SYSTEM_PROMPT.into(),
                        |prompt| note::chip_label(&prompt.name, &choices.note).into(),
                    ),
                };
            }
            return self
                .sampling
                .as_ref()
                .and_then(SamplingChoices::active_preset)
                .map_or_else(
                    || NO_SAMPLING_PRESET.into(),
                    |preset| preset.name.clone().into(),
                );
        };
        let Some(chosen) = self.chosen.as_ref() else {
            return role.nothing_chosen().into();
        };
        if let (RoleKind::Character, Some(group)) = (role, self.cast_menu_group()) {
            return format!("Cast ({})", group.cast.len()).into();
        }
        if matches!(role, RoleKind::Character) && chosen.deleted {
            return DELETED_CHARACTER.into();
        }
        let choice = chosen.choice(role);
        match choice.stored() {
            None => role.nothing_chosen().into(),
            Some(_) => self
                .choices(role)
                .into_iter()
                .find(|listed| listed.id == choice)
                .map_or_else(
                    || {
                        chosen
                            .name(role)
                            .unwrap_or(UNREADABLE_NAME)
                            .to_owned()
                            .into()
                    },
                    |choice| choice.label,
                ),
        }
    }

    /// Shows no preset as the session's, for while the presets of another session are read.
    pub(crate) fn forget_active_sampling(&mut self, cx: &mut Context<Self>) {
        if let Some(choices) = self.sampling.as_mut() {
            choices.active = None;
            cx.notify();
        }
    }

    /// Replaces the sampling presets on offer, or shows why they could not be listed.
    pub fn show_sampling(
        &mut self,
        listed: anyhow::Result<SamplingChoices>,
        cx: &mut Context<Self>,
    ) {
        match listed {
            Ok(choices) => {
                self.sampling = Some(choices);
                self.clear_error_from(&[ErrorSource::Sampling]);
            }
            Err(error) => {
                self.sampling = None;
                self.set_error(ErrorSource::Sampling, format!("{error:#}"));
            }
        }
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows the Prompt chip as loading, for while the prompts of another session are read. A
    /// Prompt menu that is open stores its note for the session it was opened for and closes.
    pub(crate) fn forget_prompt(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.prompt, PromptState::Loading) {
            self.prompt = PromptState::Loading;
            self.close_disabled_menu(cx);
            cx.notify();
        }
    }

    /// Replaces the system prompts on offer and the link of the session `session_id`, or shows
    /// why they could not be listed.
    pub fn show_prompt(
        &mut self,
        session_id: String,
        listed: anyhow::Result<PromptChoices>,
        cx: &mut Context<Self>,
    ) {
        self.prompt = match listed {
            Ok(choices) => {
                if self.pending_note.as_ref().is_some_and(|pending| {
                    pending.session_id == session_id && pending.note == choices.note
                }) {
                    self.pending_note = None;
                }
                self.clear_error_from(&[ErrorSource::Prompt]);
                PromptState::Loaded {
                    session_id,
                    choices: Box::new(choices),
                }
            }
            Err(error) => {
                self.set_error(ErrorSource::Prompt, format!("{error:#}"));
                PromptState::Failed
            }
        };
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// The system prompts on offer and the open session's link, or `None` while they are read or
    /// when they could not be listed.
    pub fn prompt(&self) -> Option<&PromptChoices> {
        match &self.prompt {
            PromptState::Loaded { choices, .. } => Some(choices),
            PromptState::Loading | PromptState::Failed => None,
        }
    }

    fn linked_prompt(&self) -> Option<&adamantine_core::system_prompt::SystemPrompt> {
        let choices = self.prompt()?;
        choices
            .prompts
            .iter()
            .find(|prompt| prompt.id == choices.linked)
    }

    /// Whether the chip shows its icon alone: the Prompt chip does while the session links its
    /// type's built-in and has no author's note, and shows the prompt's name and the note's
    /// position otherwise. The Prompt and World books chips also do while they load.
    pub fn icon_only(&self, kind: ChipKind) -> bool {
        match kind {
            ChipKind::WorldBooks => self.world_books_loading(),
            ChipKind::Prompt => match &self.prompt {
                PromptState::Loading => true,
                PromptState::Failed => false,
                PromptState::Loaded { choices, .. } => {
                    choices.linked == choices.built_in && choices.note.is_blank()
                }
            },
            ChipKind::Character | ChipKind::Persona | ChipKind::Sampling => false,
        }
    }

    /// Replaces the World books on offer, or shows why they could not be listed.
    pub fn show_world_books(
        &mut self,
        listed: anyhow::Result<Vec<SessionBook>>,
        cx: &mut Context<Self>,
    ) {
        match listed {
            Ok(books) => {
                self.world_books = WorldBooksState::Loaded(books);
                self.clear_error_from(&[ErrorSource::WorldBooks]);
            }
            Err(error) => {
                self.world_books = WorldBooksState::Failed;
                self.set_error(ErrorSource::WorldBooks, format!("{error:#}"));
            }
        }
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Replaces the choices on offer and what is chosen for the open session.
    pub fn show(
        &mut self,
        characters: Vec<CharacterEntry>,
        personas: Vec<PersonaEntry>,
        pictures: RolePictures,
        chosen: Option<Chosen>,
        cx: &mut Context<Self>,
    ) {
        self.characters = characters;
        self.personas = personas;
        self.pictures = pictures;
        self.chosen = chosen;
        self.unavailable = false;
        self.clear_error_from(&[ErrorSource::Roles, ErrorSource::Change]);
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows the open session's choice with the chips disabled and `message` saying why the
    /// choices could not be listed.
    pub fn show_unavailable(
        &mut self,
        chosen: Option<Chosen>,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.characters.clear();
        self.personas.clear();
        self.pictures = RolePictures::default();
        self.chosen = chosen;
        self.unavailable = true;
        self.set_error(ErrorSource::Roles, message);
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.set_error(ErrorSource::Change, message);
        cx.notify();
    }

    /// Puts the keyboard focus on a chip and opens its menu. A disabled chip only takes the
    /// focus, and the error is why it is disabled.
    pub fn open_menu(
        &mut self,
        kind: ChipKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if let Some(reason) = self.disabled_reason(kind) {
            return Err(reason);
        }
        // Focus moves into the menu once the popover opens, and the popover returns it to what
        // holds it now when it closes.
        window.focus(self.focus(kind), cx);
        self.drop_menu(cx);
        self.menu = Some(self.new_menu(kind, window, cx));
        cx.notify();
        Ok(())
    }

    fn new_menu(&self, kind: ChipKind, window: &mut Window, cx: &mut Context<Self>) -> OpenMenu {
        let note = match (kind, &self.prompt) {
            (
                ChipKind::Prompt,
                PromptState::Loaded {
                    session_id,
                    choices,
                },
            ) => {
                let pending = self
                    .pending_note
                    .as_ref()
                    .filter(|pending| pending.session_id == *session_id);
                let note = pending.map_or(&choices.note, |pending| &pending.note);
                let mut editor = NoteEditor::new(session_id.clone(), note, window, cx);
                editor.retry = pending.is_some_and(|pending| pending.failed);
                Some(editor)
            }
            _ => None,
        };
        // A cast of at most eight goes without a filter.
        let filter = if self.is_cast_menu(kind) {
            None
        } else {
            kind.filter_placeholder()
        };
        OpenMenu {
            kind,
            state: MenuState::new(filter, window, cx),
            note,
        }
    }

    /// Closes the open menu without moving the keyboard focus, storing the author's note it was
    /// editing for the session it was opened for.
    pub fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        if self.drop_menu(cx).is_some() {
            cx.notify();
        }
    }

    /// Closes the open menu and returns the keyboard focus to its chip.
    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.drop_menu(cx) {
            window.focus(self.focus(menu.kind), cx);
            cx.notify();
        }
    }

    /// Takes the open menu away after storing the author's note it was editing, which is the
    /// one way a menu goes: none drops a note unstored.
    fn drop_menu(&mut self, cx: &mut Context<Self>) -> Option<OpenMenu> {
        self.store_note(cx);
        self.menu.take()
    }

    /// Follows the popover opening or closing on its own: a click or key press on the chip, or a
    /// click outside the menu.
    fn menu_toggled(
        &mut self,
        kind: ChipKind,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open {
            self.drop_menu(cx);
            let menu = self.new_menu(kind, window, cx);
            window.focus(&menu.state.focus_handle(cx), cx);
            self.menu = Some(menu);
        } else if self.open_menu_kind() == Some(kind) {
            self.drop_menu(cx);
        }
        cx.notify();
    }

    fn close_disabled_menu(&mut self, cx: &mut Context<Self>) {
        if self
            .open_menu_kind()
            .is_some_and(|kind| self.disabled_reason(kind).is_some())
        {
            self.drop_menu(cx);
        }
    }

    fn focus(&self, kind: ChipKind) -> &FocusHandle {
        match kind {
            ChipKind::Character => &self.character_focus,
            ChipKind::Persona => &self.persona_focus,
            ChipKind::Sampling => &self.sampling_focus,
            ChipKind::WorldBooks => &self.world_books_focus,
            ChipKind::Prompt => &self.prompt_focus,
        }
    }

    /// Why the chip shows its choice without a menu: a chat keeps the character and persona it
    /// was created with, and only a deleted character is replaced. A group's Character chip is
    /// the Cast chip, whose menu shows and edits the cast rather than swapping the role.
    fn locked_reason(&self, kind: ChipKind) -> Option<&'static str> {
        let chosen = self.chosen.as_ref()?;
        match kind {
            ChipKind::Character => {
                (!chosen.deleted && chosen.group.is_none()).then_some(CHARACTER_LOCKED)
            }
            ChipKind::Persona => Some(PERSONA_LOCKED),
            ChipKind::Sampling | ChipKind::WorldBooks | ChipKind::Prompt => None,
        }
    }

    /// Moves the keyboard focus on to the next chip that is a stop when it rests on a chip that
    /// has just become locked, as the character chip does once a deleted character is replaced,
    /// because a locked chip is no longer in the tab order.
    fn leave_locked_chips(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(locked) = ChipKind::ALL.into_iter().find(|&kind| {
            self.locked_reason(kind).is_some() && self.focus(kind).is_focused(window)
        }) else {
            return;
        };
        let next = ChipKind::ALL
            .into_iter()
            .skip_while(|&kind| kind != locked)
            .find(|&kind| self.locked_reason(kind).is_none());
        if let Some(next) = next {
            window.focus(self.focus(next), cx);
        }
    }

    fn disabled_reason(&self, kind: ChipKind) -> Option<&'static str> {
        if self.chosen.is_none() {
            Some(NO_OPEN_CHAT)
        } else if kind == ChipKind::Sampling {
            self.sampling.is_none().then_some(PRESETS_UNLISTED)
        } else if kind == ChipKind::WorldBooks {
            match self.world_books {
                WorldBooksState::Loading => Some(WORLD_BOOKS_LOADING),
                WorldBooksState::Failed => Some(WORLD_BOOKS_UNLISTED),
                WorldBooksState::Loaded(_) => None,
            }
        } else if kind == ChipKind::Prompt {
            match self.prompt {
                PromptState::Loading => Some(PROMPTS_LOADING),
                PromptState::Failed => Some(PROMPTS_UNLISTED),
                PromptState::Loaded { .. } => None,
            }
        } else if self.unavailable {
            Some(CHOICES_UNLISTED)
        } else {
            self.locked_reason(kind)
        }
    }

    /// One choice per stored character or persona.
    fn choices(&self, kind: RoleKind) -> Vec<Choice> {
        let stored = |id: RoleChoice, name: &str, problem: Option<&str>| Choice {
            label: name.to_owned().into(),
            picture: id
                .stored()
                .and_then(|portrait| self.picture(&portrait).cloned()),
            problem: problem.map(|problem| problem.to_owned().into()),
            id,
        };
        let entries: Vec<Choice> = match kind {
            RoleKind::Character => self
                .characters
                .iter()
                .map(|e| {
                    let id = RoleChoice::Character(Some(e.id.clone()));
                    stored(id, &e.name, e.problem.as_deref())
                })
                .collect(),
            RoleKind::Persona => self
                .personas
                .iter()
                .map(|e| {
                    let id = RoleChoice::Persona(Some(e.id.clone()));
                    stored(id, &e.name, e.problem.as_deref())
                })
                .collect(),
        };
        entries
    }

    /// The event that picking row `row` of the unfiltered menu reports, if the row can be
    /// picked.
    fn picked(&self, kind: ChipKind, row: usize) -> Option<ChipEvent> {
        if let Some(group) = self
            .cast_menu_group()
            .filter(|_| kind == ChipKind::Character)
        {
            return self.cast_rows(group).get(row)?.event();
        }
        match kind.role() {
            Some(role) => {
                let choice = self.choices(role).into_iter().nth(row)?;
                if choice.problem.is_some() {
                    return None;
                }
                choice.id.event()
            }
            None if kind == ChipKind::WorldBooks => self.toggled_world_book(row),
            None if kind == ChipKind::Prompt => self.prompt_at(row).map(ChipEvent::SystemPrompt),
            None => self.preset_at(row).map(ChipEvent::SamplingPreset),
        }
    }

    /// Reports the choice in row `row` of the unfiltered menu, and closes the menu unless it
    /// picks any number of rows.
    fn choose(&mut self, kind: ChipKind, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(event) = self.picked(kind, row) else {
            return;
        };
        if !kind.multi_select() {
            self.close_menu(window, cx);
        }
        cx.emit(event);
    }

    /// What each row of a menu filters and picks by, in the order [`Self::picked`] counts them.
    fn row_infos(&self, kind: ChipKind) -> Vec<RowInfo> {
        if let Some(group) = self
            .cast_menu_group()
            .filter(|_| kind == ChipKind::Character)
        {
            return self.cast_rows(group).iter().map(CastRow::info).collect();
        }
        match kind.role() {
            Some(role) => self.choices(role).iter().map(Choice::info).collect(),
            None if kind == ChipKind::WorldBooks => self
                .world_books()
                .unwrap_or_default()
                .iter()
                .map(world_books::info)
                .collect(),
            None if kind == ChipKind::Prompt => self
                .prompt()
                .iter()
                .flat_map(|choices| &choices.prompts)
                .map(prompt::info)
                .collect(),
            None => self
                .sampling
                .iter()
                .flat_map(|sampling| &sampling.presets)
                .map(sampling::info)
                .collect(),
        }
    }

    /// What the open menu of `kind` lists, the cast in a group, `None` for the Persona chip, which
    /// has no menu, or a Prompt menu without prompts, which cannot be open as its chip is
    /// disabled.
    fn menu_rows(&self, kind: ChipKind, cx: &App) -> Option<MenuRows> {
        if let Some(group) = self
            .cast_menu_group()
            .filter(|_| kind == ChipKind::Character)
        {
            return Some(MenuRows::Cast {
                cast: self.cast_rows(group),
                chat_mode: group.chat_mode,
            });
        }
        Some(match kind {
            ChipKind::Character => MenuRows::Role {
                choices: self.choices(RoleKind::Character),
                selected: self
                    .chosen
                    .as_ref()
                    .map_or(RoleChoice::Character(None), |chosen| {
                        chosen.choice(RoleKind::Character)
                    }),
            },
            ChipKind::Persona => return None,
            ChipKind::WorldBooks => MenuRows::WorldBooks {
                books: self.world_books().unwrap_or_default().to_vec(),
                active: self.active.clone(),
            },
            ChipKind::Prompt => {
                let choices = self.prompt()?.clone();
                let note = self
                    .menu
                    .as_ref()
                    .and_then(|menu| menu.note.as_ref())
                    .map(|editor| editor.section(&choices.card_note, cx));
                MenuRows::Prompt(Box::new(choices), note)
            }
            ChipKind::Sampling => MenuRows::Sampling(self.sampling.clone().unwrap_or_default()),
        })
    }

    fn chip(&self, kind: ChipKind, cx: &mut Context<Self>) -> AnyElement {
        let menu = self.menu.as_ref().filter(|menu| menu.kind == kind);
        let open = menu.is_some();
        let locked = self.locked_reason(kind).is_some();
        let disabled = !locked && self.disabled_reason(kind).is_some();
        let label = self.label(kind);
        let shown_label = (!self.icon_only(kind)).then(|| label.clone());
        let face = chip_face(kind, shown_label, open, disabled, locked, cx);
        let top = self.chip_tops[kind as usize].clone();
        let chip = div()
            .debug_selector(move || kind.selector().to_owned())
            .on_children_prepainted(move |bounds, _, _| {
                top.set(bounds.first().map(|bounds| bounds.top()));
            });
        if locked {
            return chip
                .child(locked_chip(kind, &label, face))
                .into_any_element();
        }
        let button = Button::new(kind.selector())
            .track_focus(self.focus(kind))
            .ghost()
            .h(CHIP_HEIGHT)
            .px(CHIP_PADDING_X)
            .rounded(CHIP_RADIUS)
            .when(open, |button| button.bg(cx.theme().accent))
            .accessibility_label(if self.is_cast_menu(kind) {
                label.to_string()
            } else {
                format!("{}: {label}", kind.title())
            })
            .aria_expanded(open)
            .disabled(disabled)
            .child(face);
        // A popover opens on any press of its trigger, so a disabled chip has none.
        if disabled {
            return chip.child(button).into_any_element();
        }

        let this = cx.entity().downgrade();
        let popover = Popover::new(("composer-chip-menu", kind as usize))
            .anchor(Anchor::BottomRight)
            .offset(MENU_OFFSET)
            // The menu draws its own surface.
            .appearance(false)
            .open(open)
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |chips, cx| {
                        chips.menu_toggled(kind, *open, window, cx);
                    })
                    .ok();
                }
            })
            .trigger(button);
        let Some((menu, rows)) = menu.and_then(|menu| Some((menu, self.menu_rows(kind, cx)?)))
        else {
            return chip.child(popover).into_any_element();
        };
        let focus = menu.state.focus_handle(cx);
        let view = MenuView::of(&menu.state);
        let top = self.chip_tops[kind as usize].clone();
        chip.child(popover.track_focus(&focus).content(move |_, _, cx| {
            let room = top
                .get()
                .map(|top| top - MENU_OFFSET - POPOVER_WINDOW_MARGIN);
            menu_content(kind, view.clone(), &rows, room, this.clone(), cx)
        }))
        .into_any_element()
    }
}

/// The chip of a choice that is not changed, which is not a control: it takes no hover, press
/// or focus, and a screen reader reads it as the label "Character: <name>".
fn locked_chip(kind: ChipKind, label: &SharedString, face: Div) -> Stateful<Div> {
    div()
        .id(("composer-chip-locked", kind as usize))
        .role(gpui::Role::Label)
        .aria_label(format!("{}: {label}", kind.title()))
        .cursor_default()
        .flex()
        .items_center()
        .justify_center()
        .h(CHIP_HEIGHT)
        .px(CHIP_PADDING_X)
        .rounded(CHIP_RADIUS)
        .child(face)
}

/// What a chip shows: the icon of its kind, the current choice, and a chevron that points up
/// while the menu is open.
fn chip_face(
    kind: ChipKind,
    label: Option<SharedString>,
    open: bool,
    disabled: bool,
    locked: bool,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    // The character's icon is drawn in the foreground colour and the other chips' icons muted.
    let icon_color = match kind {
        ChipKind::Character if !disabled => theme.foreground,
        ChipKind::Character
        | ChipKind::Persona
        | ChipKind::Sampling
        | ChipKind::WorldBooks
        | ChipKind::Prompt => muted,
    };
    let label_color = if disabled {
        muted
    } else {
        theme.foreground.opacity(CHIP_LABEL_OPACITY)
    };
    let chevron = if open {
        IconName::ChevronUp
    } else {
        IconName::ChevronDown
    };
    h_flex()
        .gap(CHIP_CONTENT_GAP)
        .child(
            Icon::new(kind.icon())
                .size(CHIP_ICON_SIZE)
                .text_color(icon_color),
        )
        .when_some(label, |face, label| {
            face.child(
                div()
                    .max_w(CHIP_LABEL_MAX_WIDTH)
                    .truncate()
                    .text_size(SECONDARY_SIZE)
                    .font_medium()
                    .text_color(label_color)
                    .child(label),
            )
        })
        .when(!locked, |face| {
            face.child(
                div()
                    .debug_selector(move || chip_chevron_selector(kind, open))
                    .child(Icon::new(chevron).size(CHIP_CHEVRON_SIZE).text_color(muted)),
            )
        })
}

/// What an open menu lists, kept as plain data because the popover builds the menu's entries
/// on every render.
enum MenuRows {
    Role {
        choices: Vec<Choice>,
        selected: RoleChoice,
    },
    Cast {
        cast: Vec<CastRow>,
        chat_mode: ChatMode,
    },
    Sampling(SamplingChoices),
    WorldBooks {
        books: Vec<SessionBook>,
        active: Vec<Activation>,
    },
    Prompt(Box<PromptChoices>, Option<NoteSection>),
}

impl MenuRows {
    fn drawn(&self, chips: &WeakEntity<ComposerChips>, cx: &App) -> Vec<MenuRow> {
        match self {
            Self::Role { choices, selected } => choices
                .iter()
                .map(|choice| role_row(choice, choice.id == *selected, chips, cx))
                .collect(),
            Self::Cast { cast: members, .. } => cast::rows(members, cx),
            Self::Sampling(choices) => sampling::rows(choices, chips, cx),
            Self::WorldBooks { books, .. } => world_books::rows(books, chips, cx),
            Self::Prompt(choices, _) => prompt::rows(choices, cx),
        }
    }
}

fn menu_content(
    kind: ChipKind,
    view: MenuView,
    rows: &MenuRows,
    room: Option<Pixels>,
    chips: WeakEntity<ComposerChips>,
    cx: &App,
) -> impl IntoElement + use<> {
    let heading = match rows {
        MenuRows::Cast { .. } => CAST_HEADING.to_owned(),
        _ => kind.heading(),
    };
    let below = match rows {
        MenuRows::Role { .. } => roles::below_rows(&chips, cx),
        MenuRows::Cast { chat_mode, .. } => cast::below_rows(*chat_mode, &chips, cx),
        MenuRows::Sampling(_) => sampling::below_rows(&chips, cx),
        MenuRows::WorldBooks { active, .. } => world_books::below_rows(active, &chips, cx),
        MenuRows::Prompt(choices, note) => prompt::below_rows(choices, note.as_ref(), &chips, cx),
    };
    let expanded_note = match rows {
        MenuRows::Prompt(_, Some(note)) if note.expanded => Some(note.text_field().clone()),
        _ => None,
    };
    let frame = if expanded_note.is_some() {
        menu::shell(heading, &view, &chips, cx).children(below)
    } else {
        menu::render(
            heading,
            view,
            rows.drawn(&chips, cx),
            below,
            chips.clone(),
            cx,
        )
    }
    .when_some(room, |frame, room| frame.max_h(room));
    let menu = match rows {
        MenuRows::Role { .. } => roles::with_actions(frame, &chips).into_any_element(),
        MenuRows::Cast { .. } => cast::with_actions(frame, &chips).into_any_element(),
        MenuRows::WorldBooks { .. } | MenuRows::Prompt(..) => frame.into_any_element(),
        MenuRows::Sampling(_) => sampling::with_actions(frame, &chips).into_any_element(),
    };
    let picking = chips.clone();
    div()
        // Space picks a row of a multi-select menu, unless the filter needs it as a character.
        .when(kind.multi_select(), |menu| {
            menu.capture_key_down(move |key_down, window, cx| {
                let taken = picking
                    .update(cx, |chips, cx| chips.space_pressed(key_down, window, cx))
                    .unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            })
        })
        // The filter field and the chat would otherwise take Escape: the first to clear its
        // text, the second to stop the reply. An expanded note takes it to collapse first.
        .capture_action(move |_: &Escape, window, cx| {
            cx.stop_propagation();
            match &expanded_note {
                Some(note) => note.update(cx, |note, cx| note.toggle_expand(window, cx)),
                None => {
                    chips
                        .update(cx, |chips, cx| chips.close_menu(window, cx))
                        .ok();
                }
            }
        })
        .child(menu)
}

/// The text column of a row: its name over an optional muted second line, each on one line.
fn row_text(name: SharedString, second: Option<SharedString>, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(TEXT_LINES_GAP)
        .child(
            div()
                .truncate()
                .text_size(cx.theme().font_size)
                .line_height(NAME_LINE_HEIGHT)
                .font_medium()
                .child(name),
        )
        .when_some(second, |text, second| {
            text.child(
                div()
                    .truncate()
                    .text_size(SECONDARY_SIZE)
                    .line_height(SECOND_LINE_HEIGHT)
                    .text_color(cx.theme().muted_foreground)
                    .child(second),
            )
        })
}

fn role_row(
    choice: &Choice,
    checked: bool,
    chips: &WeakEntity<ComposerChips>,
    cx: &App,
) -> MenuRow {
    let picture = match choice.id.stored() {
        Some(_) => portrait(&choice.label, choice.picture.clone(), MENU_PORTRAIT_WIDTH),
        None => div().w(MENU_PORTRAIT_WIDTH).flex_shrink_0(),
    };
    let problem = choice
        .problem
        .as_ref()
        .map(|problem| format!("Unreadable: {problem}").into());
    MenuRow {
        info: choice.info(),
        check: Check::when(checked),
        boxed: false,
        selector: choice.id.option_selector(),
        content: [
            picture.into_any_element(),
            row_text(choice.label.clone(), problem, cx).into_any_element(),
        ]
        .into_iter()
        // A card that cannot be read cannot open in the editor either.
        .chain(match &choice.id {
            RoleChoice::Character(Some(id)) if choice.problem.is_none() => {
                Some(roles::edit_action(id.clone(), &choice.label, chips, cx))
            }
            RoleChoice::Character(_) | RoleChoice::Persona(_) => None,
        })
        .collect(),
    }
}

impl Render for ComposerChips {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.leave_locked_chips(window, cx);
        let chips = ChipKind::ALL.map(|kind| self.chip(kind, cx));
        // The error floats under the chips, so that saying it moves neither the composer nor the
        // messages.
        let error = self.error.clone().map(|error| {
            let theme = cx.theme();
            deferred(
                div()
                    .absolute()
                    .top_full()
                    .right_0()
                    .max_w_full()
                    .occlude()
                    .px(CHIPS_GAP)
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .child(feedback_line(
                        ERROR_SELECTOR,
                        "Session not changed",
                        error.message,
                        Tone::Failed,
                        cx,
                    )),
            )
        });
        div()
            .relative()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .gap(CHIPS_GAP)
                    .children(chips),
            )
            .children(error)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use adamantine_app::session_prompt::{CardNote, CardSlot};
    use adamantine_core::sampling::{SamplingParams, SamplingPreset};
    use adamantine_core::system_prompt::SystemPrompt;
    use gpui::{
        AppContext as _, Bounds, Entity, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext,
        size,
    };
    use gpui_component::Root;

    use super::*;
    use crate::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS};

    const SMALLEST_WINDOW: (f32, f32) = (520., 400.);
    const NORMAL_WINDOW: (f32, f32) = (1200., 800.);
    const LONG_NAME: &str = "Cyd Marsh of the very long name that no row has room for";

    type Show = fn(&mut ComposerChips, &mut Context<ComposerChips>);
    /// Keys and what they report.
    type Press = (&'static str, Option<ChipEvent>);

    /// The chips at the bottom right of a window, as the composer places them.
    struct Host(Entity<ComposerChips>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .size_full()
                .justify_end()
                .pb(px(40.))
                .px(px(16.))
                .child(self.0.clone())
        }
    }

    fn uuid(number: u128) -> Uuid {
        Uuid::from_u128(number)
    }

    fn character(number: u128) -> CharacterId {
        CharacterId::from_uuid(uuid(number))
    }

    /// Shows `chosen` with the cards Ada, Bob, which cannot be read, and Cyd on offer.
    fn show_chosen(chosen: Chosen, chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let entry = |number: u128, name: &str, problem: Option<&str>| CharacterEntry {
            id: character(number),
            name: name.to_owned(),
            problem: problem.map(str::to_owned),
        };
        let characters = vec![
            entry(1, "Ada Lovelace", None),
            entry(2, "Bob Builder", Some("the card is cut short")),
            entry(3, LONG_NAME, None),
        ];
        let pictures = RolePictures::default();
        chips.show(characters, Vec::new(), pictures, Some(chosen), cx);
    }

    fn show_deleted(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let chosen = Chosen {
            deleted: true,
            ..Chosen::default()
        };
        show_chosen(chosen, chips, cx);
    }

    fn show_cast(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let member = |number: u128, name: &str, talkativeness: f32| CastMember {
            id: character(number),
            name: name.to_owned(),
            talkativeness,
        };
        let group = ChosenGroup {
            cast: vec![
                member(1, "Ada Lovelace", 0.5),
                member(2, "Bob Builder", 1.),
                member(3, LONG_NAME, 0.),
            ],
            chat_mode: ChatMode::ActionValue,
            next_likely: Some(character(1)),
        };
        let chosen = Chosen {
            group: Some(group),
            ..Chosen::default()
        };
        show_chosen(chosen, chips, cx);
    }

    fn show_speaking_cast(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_cast(chips, cx);
        let speaking = Some(character(3));
        chips.show_chain_turn(ChainTurn::Running { speaking }, cx);
    }

    fn show_presets(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_chosen(Chosen::default(), chips, cx);
        let preset = |number: u128, name: &str| SamplingPreset {
            id: uuid(number),
            name: name.to_owned(),
            params: SamplingParams::default(),
        };
        let listed = SamplingChoices {
            presets: vec![preset(1, "Default"), preset(2, "Warm")],
            active: Some(uuid(2)),
        };
        chips.show_sampling(Ok(listed), cx);
    }

    /// Books that the session attaches itself, does not attach, and that every chat attaches.
    fn show_books(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_chosen(Chosen::default(), chips, cx);
        let book = |number: u128, name: &str| SessionBook {
            id: uuid(number),
            name: name.to_owned(),
            entries: 1,
            global: number == 3,
            attached: number == 1,
        };
        let listed = vec![book(1, "Alpha"), book(2, "Beta"), book(3, "Coastline")];
        chips.show_world_books(Ok(listed), cx);
        let active = Activation {
            book: uuid(2),
            book_name: "Beta".to_owned(),
            entry: 4,
            title: "Harbour".to_owned(),
            keys: Vec::new(),
        };
        chips.show_active_entries(vec![active], cx);
    }

    fn show_prompts(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_chosen(Chosen::default(), chips, cx);
        let prompt = |number: u128, name: &str| SystemPrompt {
            id: uuid(number),
            name: name.to_owned(),
            content: String::new(),
            builtin: number == 1,
        };
        let note = |text: &str| AuthorNote {
            text: text.to_owned(),
            depth: 4,
            at_top: false,
        };
        let choices = PromptChoices {
            prompts: vec![prompt(1, "Assistant"), prompt(2, "Muse")],
            linked: uuid(2),
            built_in: uuid(1),
            card: CardSlot::Overridden {
                id: character(1),
                character: "Ada Lovelace".to_owned(),
            },
            note: note(""),
            card_note: CardNote::Card {
                id: character(1),
                note: note("Be brief."),
            },
        };
        chips.show_prompt("session".to_owned(), Ok(choices), cx);
    }

    /// A chat whose character was deleted, while nothing else is read yet.
    fn show_loading(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let chosen = Chosen {
            deleted: true,
            ..Chosen::default()
        };
        let pictures = RolePictures::default();
        chips.show(Vec::new(), Vec::new(), pictures, Some(chosen), cx);
    }

    fn show_failed(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let unreadable = || anyhow::Error::msg("The list cannot be read");
        chips.show_sampling(Err(unreadable()), cx);
        chips.show_world_books(Err(unreadable()), cx);
        chips.show_prompt("session".to_owned(), Err(unreadable()), cx);
        chips.show_unavailable(Some(Chosen::default()), "The list cannot be read", cx);
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::keyboard::bind_keys(cx);
        });
    }

    /// The chips after `show` in a window of their own, with the menu of `open` open.
    fn window_showing(
        show: Show,
        open: Option<ChipKind>,
        (width, height): (f32, f32),
        cx: &mut TestAppContext,
    ) -> (Entity<ComposerChips>, VisualTestContext) {
        let chips = cx.new(ComposerChips::new);
        let window = cx.open_window(size(px(width), px(height)), |window, cx| {
            let host = cx.new(|_| Host(chips.clone()));
            Root::new(host, window, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        chips.update(&mut visual, show);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        if let Some(kind) = open {
            chips
                .update_in(&mut visual, |chips, window, cx| {
                    chips.open_menu(kind, window, cx)
                })
                .expect("the chip opens its menu");
            visual.run_until_parked();
        }
        (chips, visual)
    }

    fn chip_selectors() -> Vec<String> {
        ChipKind::ALL
            .into_iter()
            .flat_map(|kind| {
                [
                    kind.selector().to_owned(),
                    chip_chevron_selector(kind, false),
                ]
            })
            .chain([ERROR_SELECTOR.to_owned()])
            .collect()
    }

    fn menu_selectors() -> Vec<String> {
        let fixed = [
            CHIP_MENU_SELECTOR,
            "CHARACTER",
            "CAST",
            "SAMPLING PRESET",
            "WORLD BOOKS IN THIS CHAT",
            "PROMPT",
            CHECKED_CHOICE_SELECTOR,
        ];
        let rows = (1..=3).map(uuid).flat_map(|id| {
            [
                character_option_selector(Some(id)),
                character_edit_selector(id),
                cast_member_selector(id),
                cast_next_likely_selector(id),
                cast_speaking_selector(id),
                sampling_option_selector(id),
                sampling_edit_selector(id),
                sampling_duplicate_selector(id),
                world_book_option_selector(id),
                world_book_all_chats_selector(id),
                world_book_edit_selector(id),
                prompt_option_selector(id),
            ]
        });
        let below = [
            CHARACTER_NEW_SELECTOR,
            "Speaker mode: Action value",
            CAST_EDIT_GROUP_SELECTOR,
            SAMPLING_NEW_SELECTOR,
            WORLD_BOOK_NEW_SELECTOR,
            ACTIVE_ENTRIES_SELECTOR,
            "ACTIVE IN LAST TURN (1)",
            "world-book-active-open-0",
            PROMPT_EDIT_SELECTOR,
            PROMPT_DUPLICATE_SELECTOR,
            PROMPT_NEW_SELECTOR,
            PROMPT_CARD_LINE_SELECTOR,
            PROMPT_EDIT_CHARACTER_SELECTOR,
            PROMPT_NOTE_SELECTOR,
            PROMPT_DEPTH_SELECTOR,
            PROMPT_PIN_SELECTOR,
            PROMPT_CARD_NOTE_SELECTOR,
            PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR,
            PROMPT_FOOTER_SELECTOR,
        ];
        fixed
            .map(str::to_owned)
            .into_iter()
            .chain(rows)
            .chain(below.map(str::to_owned))
            .collect()
    }

    /// Where `selector` is drawn, as "left,top widthxheight".
    fn place(selector: &str, visual: &mut VisualTestContext) -> Option<String> {
        let Bounds { origin, size } = visual.debug_bounds(selector.to_owned().leak())?;
        let [left, top, width, height] =
            [origin.x, origin.y, size.width, size.height].map(f32::from);
        Some(format!("{left},{top} {width}x{height}"))
    }

    /// What a screen reader is told of the rows and buttons of the window.
    fn announced(visual: &mut VisualTestContext) -> Vec<String> {
        visual.simulate_accessibility_activation();
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
        let tree = visual
            .update(|window, _| window.debug_a11y_tree_json())
            .expect("the window has an accessibility tree");
        let tree: serde_json::Value = serde_json::from_str(&tree).expect("the tree is JSON");
        let nodes = tree["nodes"].as_object().expect("the tree has nodes");
        nodes
            .values()
            .map(|node| &node["aria"])
            .filter_map(|aria| {
                let role = aria["role"].as_str()?;
                ["Button", "Label", "ListBoxOption", "ListItem"]
                    .contains(&role)
                    .then(|| {
                        let state = ["toggled", "expanded"]
                            .into_iter()
                            .filter_map(|state| Some(format!(" {state}={}", aria.get(state)?)))
                            .collect::<String>();
                        format!("{role} {}{state}", aria["label"])
                    })
            })
            .collect()
    }

    /// Each of the `selectors` that is drawn after `show` and where, in a normal window and in the
    /// smallest, then what a screen reader is told.
    fn drawn(
        show: Show,
        open: Option<ChipKind>,
        selectors: &[String],
        cx: &mut TestAppContext,
    ) -> Vec<String> {
        let (_, mut normal) = window_showing(show, open, NORMAL_WINDOW, cx);
        let (_, mut smallest) = window_showing(show, open, SMALLEST_WINDOW, cx);
        let places = selectors.iter().filter_map(|selector| {
            let places = [&mut normal, &mut smallest].map(|window| place(selector, window));
            let [Some(normal), Some(smallest)] = places else {
                assert_eq!(places, [None, None], "{selector} is in one of the windows");
                return None;
            };
            Some(format!("{selector} | {normal} | {smallest}"))
        });
        let places: Vec<_> = places.collect();
        // The chips' own names are the same whichever menu is open.
        let chips = if open.is_some() {
            ChipKind::ALL.len()
        } else {
            0
        };
        let heard = announced(&mut normal).into_iter().skip(chips);
        places
            .into_iter()
            .chain(heard)
            .map(|line| line.replace(&uuid(0).to_string()[..35], "#"))
            .collect()
    }

    #[gpui::test]
    fn the_chips_and_their_menus_keep_their_layout_and_names(cx: &mut TestAppContext) {
        init(cx);
        let chips = chip_selectors();
        let menus = menu_selectors();
        let character = Some(ChipKind::Character);
        let cases: [(&str, Show, Option<ChipKind>, &[String]); 8] = [
            ("loading", show_loading, None, &chips),
            ("failed", show_failed, None, &chips),
            ("deleted character", show_deleted, character, &menus),
            ("cast", show_cast, character, &menus),
            ("speaking cast", show_speaking_cast, character, &menus),
            ("sampling", show_presets, Some(ChipKind::Sampling), &menus),
            (
                "world books",
                show_books,
                Some(ChipKind::WorldBooks),
                &menus,
            ),
            ("prompt", show_prompts, Some(ChipKind::Prompt), &menus),
        ];
        let actual: Vec<String> = cases
            .into_iter()
            .flat_map(|(name, show, open, selectors)| {
                std::iter::once(format!("# {name}")).chain(drawn(show, open, selectors, cx))
            })
            .collect();

        let mut expected = include_str!("layout.txt").lines();
        for line in &actual {
            assert_eq!(
                Some(line.as_str()),
                expected.next(),
                "{}",
                actual.join("\n")
            );
        }
        assert_eq!(expected.next(), None, "drawn no more");
    }

    /// What `keys`, pressed one after the other in the freshly opened menu of `kind`, report.
    fn reported(
        show: Show,
        kind: ChipKind,
        keys: &'static str,
        cx: &mut TestAppContext,
    ) -> (Option<ChipEvent>, bool) {
        let (chips, mut visual) = window_showing(show, Some(kind), NORMAL_WINDOW, cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let seen = events.clone();
        let _reports = visual.update(|_, cx| {
            cx.subscribe(&chips, move |_, event: &ChipEvent, _| {
                seen.borrow_mut().push(event.clone());
            })
        });
        for key in keys.split(' ') {
            visual.simulate_keystrokes(key);
            visual.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse(key).expect("the key is one GPUI knows"),
            });
        }
        let mut events = events.borrow_mut();
        assert!(events.len() <= 1, "{kind:?} {keys}: {events:?}");
        let open = chips.read_with(&visual, |chips, _| chips.open_menu_kind().is_some());
        (events.pop(), open)
    }

    #[gpui::test]
    fn each_menu_answers_the_keys_its_rows_allow(cx: &mut TestAppContext) {
        use ChipEvent::{
            Character, DuplicateSamplingPreset, DuplicateSystemPrompt, EditGroup,
            EditSamplingPreset, EditStoredCharacter, EditSystemPrompt, EditWorldBook, NewCharacter,
            NewSamplingPreset, SamplingPreset, SystemPrompt, WorldBook,
        };
        init(cx);
        let [ada, cyd] = [1, 3].map(character);
        let [one, two, three] = [1, 2, 3].map(uuid);
        let edit = "down f2";
        let duplicate: &str = format!("down {DUPLICATE_ITEM_KEYS}").leak();
        let detach = WorldBook {
            id: one,
            attached: false,
        };
        // Enter, F2 and the like do nothing before a row is highlighted, the arrows go round and
        // pass over an unreadable card, and a focused button keeps Enter to itself.
        let cases: [(Show, ChipKind, &[Press]); 5] = [
            (
                show_deleted,
                ChipKind::Character,
                &[
                    ("enter", None),
                    ("f2", None),
                    ("down enter", Some(Character(ada.clone()))),
                    ("down down enter", Some(Character(cyd.clone()))),
                    ("down space", None),
                    (edit, Some(EditStoredCharacter(ada.clone()))),
                    (duplicate, None),
                    (NEW_ITEM_KEYS, Some(NewCharacter)),
                    ("down tab tab enter", Some(EditStoredCharacter(cyd.clone()))),
                ],
            ),
            (
                show_cast,
                ChipKind::Character,
                &[
                    ("enter", None),
                    ("up enter", Some(EditStoredCharacter(cyd.clone()))),
                    ("down space", None),
                    (edit, Some(EditStoredCharacter(ada.clone()))),
                    (duplicate, None),
                    (NEW_ITEM_KEYS, None),
                    ("down tab enter", Some(EditGroup)),
                ],
            ),
            (
                show_presets,
                ChipKind::Sampling,
                &[
                    ("enter", None),
                    ("down down down enter", Some(SamplingPreset(one))),
                    ("down space", None),
                    (edit, Some(EditSamplingPreset(one))),
                    (duplicate, Some(DuplicateSamplingPreset(one))),
                    (NEW_ITEM_KEYS, Some(NewSamplingPreset)),
                    ("down tab tab enter", Some(DuplicateSamplingPreset(one))),
                    ("down tab tab tab tab tab enter", Some(NewSamplingPreset)),
                ],
            ),
            (
                show_books,
                ChipKind::WorldBooks,
                &[
                    ("enter", None),
                    ("space", None),
                    ("down enter", Some(EditWorldBook(one))),
                    ("down space", Some(detach)),
                    // The last book is attached to every chat, so it opens but does not toggle.
                    ("up enter", Some(EditWorldBook(three))),
                    ("up space", None),
                    (edit, None),
                    (duplicate, None),
                    (NEW_ITEM_KEYS, None),
                    ("down tab tab enter", Some(EditWorldBook(two))),
                ],
            ),
            (
                show_prompts,
                ChipKind::Prompt,
                &[
                    ("enter", None),
                    ("down enter", Some(SystemPrompt(one))),
                    ("down space", None),
                    (edit, None),
                    (duplicate, None),
                    (NEW_ITEM_KEYS, None),
                    ("down tab enter", Some(EditSystemPrompt(two))),
                    ("down tab tab enter", Some(DuplicateSystemPrompt(two))),
                ],
            ),
        ];
        for (show, kind, presses) in cases {
            for (keys, expected) in presses {
                let stays_open = matches!(expected, None | Some(WorldBook { .. }));
                assert_eq!(
                    reported(show, kind, keys, cx),
                    (expected.clone(), stays_open),
                    "{kind:?} {keys}"
                );
            }
            assert_eq!(reported(show, kind, "down escape", cx), (None, false));
        }
    }

    #[gpui::test]
    fn a_listing_failure_stays_shown_until_its_own_listing_succeeds(cx: &mut TestAppContext) {
        let chips = cx.new(ComposerChips::new);
        let error = |cx: &mut TestAppContext| {
            chips.read_with(cx, |chips, _| chips.error().map(str::to_owned))
        };

        chips.update(cx, |chips, cx| {
            chips.show_world_books(Err(anyhow::Error::msg("config.toml is unreadable")), cx);
            chips.show(Vec::new(), Vec::new(), RolePictures::default(), None, cx);
        });
        assert_eq!(
            error(cx).as_deref(),
            Some("config.toml is unreadable"),
            "the characters landing later leave the world books' failure shown"
        );

        chips.update(cx, |chips, cx| chips.show_world_books(Ok(Vec::new()), cx));
        assert_eq!(error(cx), None);

        chips.update(cx, |chips, cx| {
            chips.fail("The change was refused", cx);
            chips.show(Vec::new(), Vec::new(), RolePictures::default(), None, cx);
        });
        assert_eq!(
            error(cx),
            None,
            "the characters landing clear a refused change"
        );
    }
}
