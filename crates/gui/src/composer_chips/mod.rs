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
use adamantine_app::sessions::NextSpeaker;
use adamantine_app::worldbooks::SessionBook;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::persona::PersonaId;
use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    Anchor, AnyElement, App, Context, Div, EventEmitter, FocusHandle, Image,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, container_query, deferred,
    div, prelude::FluentBuilder as _, px,
};

use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use uuid::Uuid;

pub use self::cast::{
    CAST_EDIT_GROUP_SELECTOR, cast_member_selector, cast_next_likely_selector,
    cast_speaking_selector,
};
use self::menu::{Menu, MenuState};
use self::note::NoteEditor;
pub use self::note::{
    PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR, PROMPT_CARD_NOTE_SELECTOR,
    PROMPT_DEPTH_ERROR_SELECTOR, PROMPT_DEPTH_SELECTOR, PROMPT_EACH_SPEAKER_NOTE,
    PROMPT_NOTE_EXPAND_SELECTOR, PROMPT_NOTE_SELECTOR, PROMPT_PIN_SELECTOR,
};
pub use self::prompt::{
    PROMPT_CARD_LINE_SELECTOR, PROMPT_DUPLICATE_SELECTOR, PROMPT_EDIT_CHARACTER_SELECTOR,
    PROMPT_EDIT_SELECTOR, PROMPT_FOOTER_SELECTOR, PROMPT_NEW_SELECTOR, prompt_option_selector,
};
pub use self::roles::{CHARACTER_NEW_SELECTOR, character_edit_selector, character_option_selector};
pub(crate) use self::sampling::summary as sampling_summary;
pub use self::sampling::{
    SAMPLING_NEW_SELECTOR, SamplingChoices, sampling_duplicate_selector, sampling_edit_selector,
    sampling_option_selector,
};
pub use self::world_books::{
    ACTIVE_ENTRIES_SELECTOR, WORLD_BOOK_NEW_SELECTOR, active_entry_open_selector,
    world_book_edit_selector, world_book_every_session_selector, world_book_option_selector,
};
use crate::feedback_line::{Tone, feedback_line};
use crate::portrait::PortraitId;
use crate::theme::type_scale::SECONDARY_SIZE;
use crate::tooltip::tooltipped;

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
const UNREADABLE_NAME: &str = "Unreadable";
const DELETED_CHARACTER: &str = "Deleted";
/// Why the Character chip opens no menu while the chat's character exists.
const CHARACTER_LOCKED: &str = "A session keeps the character it was created with";
/// Why the Persona chip opens no menu.
const PERSONA_LOCKED: &str = "A session keeps the persona it was created with";
const NO_CHARACTER: &str = "No character";
const NO_PERSONA: &str = "No persona";
const NO_OPEN_CHAT: &str = "No session is open";
const CHOICES_UNLISTED: &str = "The characters and personas cannot be listed";
pub(crate) const PRESETS_UNLISTED: &str = "The sampling presets cannot be listed";
const PROMPTS_UNLISTED: &str = "The system prompts cannot be listed";
const PROMPTS_LOADING: &str = "The system prompts are loading";
const NO_SYSTEM_PROMPT: &str = "No prompt";
const NO_SAMPLING_PRESET: &str = "No preset";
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
/// The narrowest row whose chips show their labels. In a narrower one a label would have room for a
/// few letters only, so every chip shows just its icon there.
const LABELLED_ROW_MIN_WIDTH: Pixels = px(400.);
const CHIP_HEIGHT: Pixels = px(28.);
const CHIP_RADIUS: Pixels = px(8.);
const CHIP_PADDING_X: Pixels = px(3.);
const CHIP_CONTENT_GAP: Pixels = px(3.);
const CHIP_ICON_SIZE: Pixels = px(16.);
const CHIP_CHEVRON_SIZE: Pixels = px(10.);
const NOTE_MARK_SIZE: Pixels = px(6.);
const CHIP_LABEL_OPACITY: f32 = 0.85;
/// How many times its share a chip may take in a wide row, so that the chips stay together.
const CHIP_MAX_GROWTH: f32 = 1.25;
/// The width of a chip that shows its icon and a chevron, and of one that shows its icon alone.
const CHIP_MENU_ICON_WIDTH: Pixels = px(35.);
const CHIP_PLAIN_ICON_WIDTH: Pixels = px(22.);
const ERROR_PADDING_X: Pixels = px(4.);

/// Names the dot on the Prompt chip's icon that says the session has an author's note.
pub const PROMPT_NOTE_MARK_SELECTOR: &str = "prompt-chip-note-mark";

/// Names a chip's chevron, which points up while the chip's menu is open.
pub fn chip_chevron_selector(kind: ChipKind, open: bool) -> String {
    let direction = if open { "up" } else { "down" };
    format!("{}-chevron-{direction}", kind.selector())
}

/// Names the text drawn on a chip, which is `label` as long as it is not cut.
fn chip_label_selector(kind: ChipKind, label: &str) -> String {
    format!("{}-label {label}", kind.selector())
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
    pub const ALL: [ChipKind; 5] = [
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

    fn selector(self) -> &'static str {
        match self {
            Self::Character => CHARACTER_CHIP_SELECTOR,
            Self::Persona => PERSONA_CHIP_SELECTOR,
            Self::Sampling => SAMPLING_CHIP_SELECTOR,
            Self::WorldBooks => WORLD_BOOKS_CHIP_SELECTOR,
            Self::Prompt => PROMPT_CHIP_SELECTOR,
        }
    }

    /// The chip's share of a row that shows labels: room for a usual name and for every word of the
    /// app's own, or for World books for two counts of two digits. It never depends on the label
    /// itself, so that no label moves another chip. Together they fill the row of a normal window.
    fn labelled_width(self) -> Pixels {
        match self {
            Self::Character => px(100.),
            Self::Persona => px(92.),
            Self::Sampling => px(82.),
            Self::WorldBooks => px(70.),
            Self::Prompt => px(91.),
        }
    }

    /// The chip's width in a row that shows only icons. A chip that can have a menu keeps the place
    /// of its chevron without one, so that no chip moves when it gets the menu.
    fn icon_width(self) -> Pixels {
        match self {
            Self::Persona => CHIP_PLAIN_ICON_WIDTH,
            Self::Character | Self::Sampling | Self::WorldBooks | Self::Prompt => {
                CHIP_MENU_ICON_WIDTH
            }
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
}

/// What a chip can do now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChipState {
    /// Nothing: it only tells the choice.
    Label,
    /// It has a menu that cannot be opened now.
    Disabled,
    Closed,
    Open,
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
    /// Who the speaker mode would choose next.
    pub next_speaker: NextSpeaker,
}

/// A member of a group's cast.
#[derive(Clone, Debug, PartialEq)]
pub struct CastMember {
    pub id: CharacterId,
    /// The name stored for the member.
    pub name: String,
    pub talkativeness: f32,
}

/// The stored pictures of the choices. A choice without one draws a monogram.
#[derive(Default)]
pub struct RolePictures {
    pub characters: HashMap<CharacterId, Arc<Image>>,
    pub personas: HashMap<PersonaId, Arc<Image>>,
}

/// The stored characters and personas.
#[derive(Default)]
struct Roles {
    characters: Vec<CharacterEntry>,
    personas: Vec<PersonaEntry>,
    pictures: RolePictures,
}

/// What a chip offers when it is read anew for each session.
enum Loadable<T> {
    /// It is being read for the open session, or no session was opened yet. `failed` is why the
    /// reading before failed, which stays said until this one lands.
    Loading {
        failed: Option<SharedString>,
    },
    Loaded(T),
    /// Why it could not be read.
    Failed(SharedString),
}

impl<T> Loadable<T> {
    fn loaded(&self) -> Option<&T> {
        match self {
            Self::Loaded(value) => Some(value),
            Self::Loading { .. } | Self::Failed(_) => None,
        }
    }

    fn is_loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    /// Why the last reading that landed failed.
    fn failure(&self) -> Option<&SharedString> {
        match self {
            Self::Loading { failed } => failed.as_ref(),
            Self::Loaded(_) => None,
            Self::Failed(message) => Some(message),
        }
    }

    fn reload(&mut self) {
        *self = Self::Loading {
            failed: self.failure().cloned(),
        };
    }

    /// The reason to disable the chip: `loading` or `failed` until the reading has landed.
    fn missing(&self, loading: &'static str, failed: &'static str) -> Option<&'static str> {
        match self {
            Self::Loading { .. } => Some(loading),
            Self::Loaded(_) => None,
            Self::Failed(_) => Some(failed),
        }
    }
}

/// The system prompts and the author's note as read for the session `session_id`.
struct SessionPrompt {
    session_id: String,
    choices: PromptChoices,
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

pub struct ComposerChips {
    composer_focus: FocusHandle,
    /// In the order of [`ChipKind::ALL`].
    focus: [FocusHandle; ChipKind::ALL.len()],
    /// The characters and personas, or why they could not be listed, which disables their chips.
    roles: Result<Roles, SharedString>,
    /// `None` while no session is open, which leaves the chips as labels.
    chosen: Option<Chosen>,
    /// Where the open group's turn chain is, which the Cast menu marks.
    chain: ChainTurn,
    /// The presets, or why they could not be listed, which disables the Sampling preset chip.
    /// They belong to no session, so they stay on offer while the next session's link is read.
    sampling: Result<SamplingChoices, SharedString>,
    /// Every stored book as the open session sees it.
    world_books: Loadable<Vec<SessionBook>>,
    /// The open session's Active entries, in injection order.
    active: Vec<Activation>,
    prompt: Loadable<SessionPrompt>,
    pending_note: Option<PendingNote>,
    /// Why the last change asked for from a chip was refused, until the open session is shown
    /// again or a reading fails.
    refused: Option<SharedString>,
    menu: Option<OpenMenu>,
    /// Where each chip was last drawn, in the order of [`ChipKind::ALL`]. A menu is no taller
    /// than the room above its chip.
    chip_tops: [Rc<Cell<Option<Pixels>>>; ChipKind::ALL.len()],
}

impl EventEmitter<ChipEvent> for ComposerChips {}

impl ComposerChips {
    pub fn new(composer_focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self {
            composer_focus,
            focus: std::array::from_fn(|_| cx.focus_handle()),
            roles: Ok(Roles::default()),
            chosen: None,
            chain: ChainTurn::Idle,
            sampling: Ok(SamplingChoices::default()),
            world_books: Loadable::Loading { failed: None },
            active: Vec::new(),
            prompt: Loadable::Loading { failed: None },
            pending_note: None,
            refused: None,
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
        self.roles.as_ref().map_or(&[], |roles| &roles.characters)
    }

    pub fn personas(&self) -> &[PersonaEntry] {
        self.roles.as_ref().map_or(&[], |roles| &roles.personas)
    }

    pub fn picture(&self, portrait: &PortraitId) -> Option<&Arc<Image>> {
        let pictures = &self.roles.as_ref().ok()?.pictures;
        match portrait {
            PortraitId::Character(id) => pictures.characters.get(id),
            PortraitId::Persona(id) => pictures.personas.get(id),
        }
    }

    /// The sampling presets on offer, or `None` when they could not be listed.
    pub fn sampling(&self) -> Option<&SamplingChoices> {
        self.sampling.as_ref().ok()
    }

    /// The World books on offer, or `None` while they are read or when they could not be listed.
    pub fn world_books(&self) -> Option<&[SessionBook]> {
        self.world_books.loaded().map(Vec::as_slice)
    }

    /// The character and persona shown as chosen, or `None` when no session is open.
    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    /// What is said under the chips: why the last change was refused, else why the first chip that
    /// could not read its choices could not.
    pub fn error(&self) -> Option<&str> {
        self.refused
            .as_ref()
            .or(self.roles.as_ref().err())
            .or(self.sampling.as_ref().err())
            .or(self.world_books.failure())
            .or(self.prompt.failure())
            .map(SharedString::as_ref)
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

    /// The message of a failed reading, which takes the place of a refused change's.
    fn reading_failed(&mut self, error: &anyhow::Error) -> SharedString {
        self.refused = None;
        format!("{error:#}").into()
    }

    /// The text on a chip: the choice's name, "Cast (N)" for a group of N, "Deleted"
    /// when every character of the session was deleted, the stored name when the card or persona
    /// is not among the choices, why there is nothing to choose, or for the World books chip how
    /// many books apply and how many entries are active.
    pub fn label(&self, kind: ChipKind) -> SharedString {
        let chosen = self.chosen.as_ref();
        match kind {
            ChipKind::Character => {
                if let Some(group) = self.cast_menu_group() {
                    return format!("Cast ({})", group.cast.len()).into();
                }
                if chosen.is_some_and(|chosen| chosen.deleted) {
                    return DELETED_CHARACTER.into();
                }
                let listed = self.characters().iter().map(|e| (&e.id, &e.name));
                role_label(chosen.map(|chosen| &chosen.character), listed, NO_CHARACTER)
            }
            ChipKind::Persona => {
                let listed = self.personas().iter().map(|e| (&e.id, &e.name));
                role_label(chosen.map(|chosen| &chosen.persona), listed, NO_PERSONA)
            }
            ChipKind::Sampling => self
                .sampling()
                .and_then(SamplingChoices::active_preset)
                .map_or_else(
                    || NO_SAMPLING_PRESET.into(),
                    |preset| preset.name.clone().into(),
                ),
            ChipKind::WorldBooks if self.is_loading(kind) => WORLD_BOOKS_LOADING.into(),
            ChipKind::WorldBooks => {
                world_books::label(self.applying_world_books(), self.active.len()).into()
            }
            ChipKind::Prompt if self.is_loading(kind) => PROMPTS_LOADING.into(),
            ChipKind::Prompt => self
                .prompt()
                .and_then(|choices| {
                    let name = &linked_prompt(choices)?.name;
                    Some(note::chip_label(name, &choices.note).into())
                })
                .unwrap_or_else(|| NO_SYSTEM_PROMPT.into()),
        }
    }

    /// What the chip has room to draw of its [`Self::label`]. `None` while what it tells is not
    /// read, or could not be.
    fn drawn_label(&self, kind: ChipKind) -> Option<SharedString> {
        match kind {
            _ if self.chosen.is_none() => Some(self.label(kind)),
            ChipKind::Character | ChipKind::Persona => Some(self.label(kind)),
            ChipKind::Sampling => Some(self.sampling()?.active_preset()?.name.clone().into()),
            ChipKind::WorldBooks => {
                self.world_books()?;
                let label =
                    world_books::drawn_label(self.applying_world_books(), self.active.len());
                Some(label.into())
            }
            ChipKind::Prompt => Some(linked_prompt(self.prompt()?)?.name.clone().into()),
        }
    }

    /// Shows no preset as the session's, for while the presets of another session are read.
    pub(crate) fn forget_active_sampling(&mut self, cx: &mut Context<Self>) {
        if let Ok(choices) = self.sampling.as_mut() {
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
        self.sampling = listed.map_err(|error| self.reading_failed(&error));
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows the Prompt chip as loading, for while the prompts of another session are read. A
    /// Prompt menu that is open stores its note for the session it was opened for and closes.
    pub(crate) fn forget_prompt(&mut self, cx: &mut Context<Self>) {
        if !self.prompt.is_loading() {
            self.prompt.reload();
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
                Loadable::Loaded(SessionPrompt {
                    session_id,
                    choices,
                })
            }
            Err(error) => Loadable::Failed(self.reading_failed(&error)),
        };
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// The system prompts on offer and the open session's link, or `None` while they are read or
    /// when they could not be listed.
    pub fn prompt(&self) -> Option<&PromptChoices> {
        self.prompt.loaded().map(|prompt| &prompt.choices)
    }

    /// Whether what the chip tells is being read for the open session, during which it shows no
    /// label, as the reading is over before one could be read.
    pub fn is_loading(&self, kind: ChipKind) -> bool {
        self.chosen.is_some()
            && match kind {
                ChipKind::WorldBooks => self.world_books.is_loading(),
                ChipKind::Prompt => self.prompt.is_loading(),
                ChipKind::Character | ChipKind::Persona | ChipKind::Sampling => false,
            }
    }

    /// Replaces the World books on offer, or shows why they could not be listed.
    pub fn show_world_books(
        &mut self,
        listed: anyhow::Result<Vec<SessionBook>>,
        cx: &mut Context<Self>,
    ) {
        self.world_books = match listed {
            Ok(books) => Loadable::Loaded(books),
            Err(error) => Loadable::Failed(self.reading_failed(&error)),
        };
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
        self.roles = Ok(Roles {
            characters,
            personas,
            pictures,
        });
        self.chosen = chosen;
        self.refused = None;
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
        self.roles = Err(message.into());
        self.chosen = chosen;
        self.refused = None;
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.refused = Some(message.into());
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
        let note = self
            .prompt
            .loaded()
            .filter(|_| kind == ChipKind::Prompt)
            .map(|prompt| {
                let pending = self
                    .pending_note
                    .as_ref()
                    .filter(|pending| pending.session_id == prompt.session_id);
                let note = pending.map_or(&prompt.choices.note, |pending| &pending.note);
                let mut editor = NoteEditor::new(prompt.session_id.clone(), note, window, cx);
                editor.retry = pending.is_some_and(|pending| pending.failed);
                editor
            });
        OpenMenu {
            kind,
            state: MenuState::new(self.contents(kind, cx).as_ref(), window, cx),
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
            window.focus(&menu.state.view.focus_handle(cx), cx);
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
        &self.focus[kind as usize]
    }

    /// Why the chip is a label: no session is open to choose anything for, or the chip shows a
    /// choice without a menu. A chat keeps the character and persona it was created with, and only
    /// a deleted character is replaced. A group's Character chip is the Cast chip, whose menu shows
    /// and edits the cast rather than swapping the role.
    fn locked_reason(&self, kind: ChipKind) -> Option<&'static str> {
        let Some(chosen) = self.chosen.as_ref() else {
            return Some(NO_OPEN_CHAT);
        };
        match kind {
            ChipKind::Character => {
                (!chosen.deleted && chosen.group.is_none()).then_some(CHARACTER_LOCKED)
            }
            ChipKind::Persona => Some(PERSONA_LOCKED),
            ChipKind::Sampling | ChipKind::WorldBooks | ChipKind::Prompt => None,
        }
    }

    /// Moves the keyboard focus on to the next chip that is a stop, or to the composer when there
    /// is none, when it rests on a chip that has just become locked, as the character chip does
    /// once a deleted character is replaced, because a locked chip is no longer in the tab order.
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
        let next = next.map_or(&self.composer_focus, |next| self.focus(next));
        window.focus(next, cx);
    }

    fn disabled_reason(&self, kind: ChipKind) -> Option<&'static str> {
        if self.chosen.is_none() {
            return Some(NO_OPEN_CHAT);
        }
        match kind {
            ChipKind::Character | ChipKind::Persona if self.roles.is_err() => {
                Some(CHOICES_UNLISTED)
            }
            ChipKind::Character | ChipKind::Persona => self.locked_reason(kind),
            ChipKind::Sampling => self.sampling.is_err().then_some(PRESETS_UNLISTED),
            ChipKind::WorldBooks => self
                .world_books
                .missing(WORLD_BOOKS_LOADING, WORLD_BOOKS_UNLISTED),
            ChipKind::Prompt => self.prompt.missing(PROMPTS_LOADING, PROMPTS_UNLISTED),
        }
    }

    /// What the menu of `kind` holds now, the cast in a group; `None` for the Persona chip, which
    /// has no menu, and for choices that are not read.
    fn contents(&self, kind: ChipKind, cx: &App) -> Option<Menu> {
        match kind {
            ChipKind::Character => {
                let roles = self.roles.as_ref().ok()?;
                Some(match self.cast_menu_group() {
                    Some(group) => cast::menu(group, roles, &self.chain),
                    None => roles::menu(roles),
                })
            }
            ChipKind::Persona => None,
            ChipKind::Sampling => self.sampling().map(sampling::menu),
            ChipKind::WorldBooks => self
                .world_books()
                .map(|books| world_books::menu(books, &self.active)),
            ChipKind::Prompt => {
                let choices = self.prompt()?;
                let editor = self.menu.as_ref().and_then(|menu| menu.note.as_ref());
                let note = editor.map(|editor| editor.section(&choices.card_note, cx));
                Some(prompt::menu(choices, note))
            }
        }
    }

    fn chip_state(&self, kind: ChipKind) -> ChipState {
        if self.locked_reason(kind).is_some() {
            ChipState::Label
        } else if self.disabled_reason(kind).is_some() {
            ChipState::Disabled
        } else if self.open_menu_kind() == Some(kind) {
            ChipState::Open
        } else {
            ChipState::Closed
        }
    }

    /// The chips in one row of `width`, which alone decides where each of them is and whether they
    /// show their labels.
    fn row(&self, width: Pixels, cx: &mut Context<Self>) -> Div {
        let labelled = width >= LABELLED_ROW_MIN_WIDTH;
        let chips = ChipKind::ALL.map(|kind| {
            let chip = self.chip(kind, labelled, cx);
            if labelled {
                let share = kind.labelled_width();
                chip.min_w_0()
                    .flex_1()
                    .flex_basis(share)
                    .max_w(share * CHIP_MAX_GROWTH)
            } else {
                chip.flex_none().w(kind.icon_width())
            }
        });
        h_flex().w_full().justify_end().children(chips)
    }

    /// The chip of `kind`, with its label beside its icon when `labelled`. Its tooltip has its name
    /// and its whole label either way.
    fn chip(&self, kind: ChipKind, labelled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let name = SharedString::from(
            if kind == ChipKind::Character && self.cast_menu_group().is_some() {
                self.label(kind).to_string()
            } else {
                format!("{}: {}", kind.title(), self.label(kind))
            },
        );
        let state = self.chip_state(kind);
        let label = labelled.then(|| self.drawn_label(kind)).flatten();
        let noted = kind == ChipKind::Prompt
            && self
                .prompt()
                .is_some_and(|choices| !choices.note.is_blank());
        let face = chip_face(kind, label, noted, state, cx);
        let control = if state == ChipState::Label {
            locked_chip(kind, name.clone(), face).into_any_element()
        } else {
            self.menu_chip(kind, name.clone(), state, face, cx)
        };
        let top = self.chip_tops[kind as usize].clone();
        let chip = div()
            .on_children_prepainted(move |bounds, _, _| {
                top.set(bounds.first().map(|bounds| bounds.top()));
            })
            .child(control);
        tooltipped(
            kind.selector(),
            (state != ChipState::Open).then_some(name),
            chip,
        )
    }

    /// A chip with a menu, which a disabled one cannot open.
    fn menu_chip(
        &self,
        kind: ChipKind,
        name: SharedString,
        state: ChipState,
        face: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = state == ChipState::Open;
        let disabled = state == ChipState::Disabled;
        let button = Button::new(kind.selector())
            .track_focus(self.focus(kind))
            .ghost()
            .w_full()
            .h(CHIP_HEIGHT)
            .px(CHIP_PADDING_X)
            .rounded(CHIP_RADIUS)
            .when(open, |button| button.bg(cx.theme().accent))
            .accessibility_label(name)
            .aria_expanded(open)
            .disabled(disabled)
            .child(face);
        // A popover opens on any press of its trigger, so a disabled chip has none.
        if disabled {
            return button.into_any_element();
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
            .trigger_style(StyleRefinement::default().w_full())
            .trigger(button);
        let menu = self.menu.as_ref().filter(|_| open);
        let Some((menu, contents)) = menu.zip(self.contents(kind, cx)) else {
            return popover.into_any_element();
        };
        let view = menu.state.view.clone();
        let focus = view.focus_handle(cx);
        let top = self.chip_tops[kind as usize].clone();
        popover
            .track_focus(&focus)
            .content(move |_, window, cx| {
                // The popover keeps its margin from the frame, which is inside the shadow.
                let shadow = window.client_inset().unwrap_or_default();
                let room = top
                    .get()
                    .map(|top| top - MENU_OFFSET - POPOVER_WINDOW_MARGIN - shadow);
                menu::render(&contents, &view, room, &this, cx)
            })
            .into_any_element()
    }
}

/// The chip of a choice that is not changed, which is not a control: it takes no hover, press
/// or focus, and a screen reader reads it as the label `name`.
fn locked_chip(kind: ChipKind, name: SharedString, face: Div) -> Stateful<Div> {
    div()
        .id(("composer-chip-locked", kind as usize))
        .role(gpui::Role::Label)
        .aria_label(name)
        .cursor_default()
        .flex()
        .items_center()
        .h(CHIP_HEIGHT)
        .px(CHIP_PADDING_X)
        .rounded(CHIP_RADIUS)
        .child(face)
}

/// What a chip shows: the icon of its kind, marked with a dot when `noted`, `label` if it has room
/// for one, and for a chip with a menu a chevron that points up while the menu is open.
fn chip_face(
    kind: ChipKind,
    label: Option<SharedString>,
    noted: bool,
    state: ChipState,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let disabled = state == ChipState::Disabled;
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
    let chevron = match state {
        ChipState::Label => None,
        ChipState::Open => Some(IconName::ChevronUp),
        ChipState::Disabled | ChipState::Closed => Some(IconName::ChevronDown),
    };
    h_flex()
        .w_full()
        .min_w_0()
        .gap(CHIP_CONTENT_GAP)
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .child(
                    Icon::new(kind.icon())
                        .size(CHIP_ICON_SIZE)
                        .text_color(icon_color),
                )
                .when(noted, |icon| {
                    icon.child(
                        div()
                            .debug_selector(|| PROMPT_NOTE_MARK_SELECTOR.to_owned())
                            .absolute()
                            .top_0()
                            .right_0()
                            .size(NOTE_MARK_SIZE)
                            .rounded_full()
                            .bg(theme.primary),
                    )
                }),
        )
        .when_some(label, |face, label| {
            face.child(
                div()
                    .debug_selector(|| chip_label_selector(kind, &label))
                    .min_w_0()
                    .truncate()
                    .text_size(SECONDARY_SIZE)
                    .font_medium()
                    .text_color(label_color)
                    .child(label),
            )
        })
        .when_some(chevron, |face, chevron| {
            face.child(
                div()
                    .flex_shrink_0()
                    .debug_selector(move || chip_chevron_selector(kind, state == ChipState::Open))
                    .child(Icon::new(chevron).size(CHIP_CHEVRON_SIZE).text_color(muted)),
            )
        })
}

/// The text on the chip of `chosen`, a character or persona: its name among those `listed`, else
/// the name stored for it, or `nothing` when the session goes without one.
fn role_label<'a, Id: PartialEq + 'a>(
    chosen: Option<&ChosenRole<Id>>,
    mut listed: impl Iterator<Item = (&'a Id, &'a String)>,
    nothing: &'static str,
) -> SharedString {
    let Some((id, stored)) = chosen.and_then(|role| Some((role.id.as_ref()?, &role.name))) else {
        return nothing.into();
    };
    listed
        .find_map(|(listed, name)| (listed == id).then_some(name))
        .or(stored.as_ref())
        .map_or_else(|| UNREADABLE_NAME.into(), SharedString::from)
}

/// The session's prompt, or `None` when it is not among the choices.
fn linked_prompt(choices: &PromptChoices) -> Option<&SystemPrompt> {
    let linked = choices.linked;
    choices.prompts.iter().find(|prompt| prompt.id == linked)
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

impl Render for ComposerChips {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.leave_locked_chips(window, cx);
        // The error floats under the chips, so that saying it moves neither the composer nor the
        // messages.
        let error = self.error().map(|error| {
            let theme = cx.theme();
            deferred(
                div()
                    .absolute()
                    .top_full()
                    .right_0()
                    .max_w_full()
                    .occlude()
                    .px(ERROR_PADDING_X)
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .child(feedback_line(
                        ERROR_SELECTOR,
                        "Session not changed",
                        error.to_owned(),
                        Tone::Failed,
                    )),
            )
        });
        let this = cx.entity();
        let row = container_query(move |row, _, cx| {
            this.update(cx, |chips, cx| chips.row(row.width, cx))
        });
        div().relative().child(row.h(CHIP_HEIGHT)).children(error)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use adamantine_app::session_prompt::{CardNote, CardSlot};
    use adamantine_core::sampling::{SamplingParams, SamplingPreset};
    use gpui::{
        AppContext as _, Bounds, Entity, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext,
        size,
    };
    use gpui_component::Root;

    use super::*;
    use crate::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS};

    const SMALLEST_WINDOW: (f32, f32) = (520., 400.);
    const NORMAL_WINDOW: (f32, f32) = (1200., 800.);
    /// How wide the composer makes the chips' row in those windows.
    const SMALLEST_ROW: Pixels = px(194.);
    const NORMAL_ROW: Pixels = px(437.);
    const LONG_NAME: &str = "Cyd Marsh of the very long name that no row has room for";

    type Show = fn(&mut ComposerChips, &mut Context<ComposerChips>);
    /// Keys and what they report.
    type Press = (&'static str, Option<ChipEvent>);

    /// The chips at the bottom right of a window, as the composer places them.
    struct Host(Entity<ComposerChips>);

    impl Render for Host {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let smallest = window.viewport_size().width <= px(SMALLEST_WINDOW.0);
            let row = if smallest { SMALLEST_ROW } else { NORMAL_ROW };
            v_flex()
                .size_full()
                .justify_end()
                .items_end()
                .pb(px(40.))
                .px(px(16.))
                .child(div().w(row).child(self.0.clone()))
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
            next_speaker: NextSpeaker::Likely(character(1)),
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

    /// Offers one preset per name, with the second linked to the session.
    fn show_presets_named(
        names: &[&str],
        chips: &mut ComposerChips,
        cx: &mut Context<ComposerChips>,
    ) {
        show_chosen(Chosen::default(), chips, cx);
        let preset = |(number, name): (u128, &&str)| SamplingPreset {
            id: uuid(number),
            name: (*name).to_owned(),
            params: SamplingParams::default(),
        };
        let listed = SamplingChoices {
            presets: (1..).zip(names).map(preset).collect(),
            active: Some(uuid(2)),
        };
        chips.show_sampling(Ok(listed), cx);
    }

    fn show_presets(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_presets_named(&["Default", "Warm"], chips, cx);
    }

    /// One preset more than the menu shows at once.
    fn show_scrolling_presets(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_presets_named(&["A", "B", "C", "D", "E", "F", "G"], chips, cx);
    }

    /// Books that the session attaches itself, does not attach, and that every session attaches.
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
        let chips = cx.new(|cx| ComposerChips::new(cx.focus_handle(), cx));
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
            "WORLD BOOKS IN THIS SESSION",
            "PROMPT",
            CHECKED_CHOICE_SELECTOR,
        ];
        let rows = (1..=3).map(uuid).flat_map(|id| {
            [
                character_option_selector(id),
                character_edit_selector(id),
                cast_member_selector(id),
                cast_next_likely_selector(id),
                cast_speaking_selector(id),
                sampling_option_selector(id),
                sampling_edit_selector(id),
                sampling_duplicate_selector(id),
                world_book_option_selector(id),
                world_book_every_session_selector(id),
                world_book_edit_selector(id),
                prompt_option_selector(id),
            ]
        });
        let below = [
            CHARACTER_NEW_SELECTOR,
            "Speaker mode: By talkativeness",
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

    /// Sets every chip to what it tells of a session with these choices.
    #[cfg(target_os = "linux")]
    fn show_session(
        chosen: Chosen,
        (applying, active): (u128, usize),
        (prompt, note): (&str, &str),
        chips: &mut ComposerChips,
        cx: &mut Context<ComposerChips>,
    ) {
        show_presets_named(&["Warm", "Default"], chips, cx);
        show_chosen(chosen, chips, cx);
        let book = |number: u128| SessionBook {
            id: uuid(number),
            name: format!("Book {number}"),
            attached: true,
            global: false,
            entries: 1,
        };
        chips.show_world_books(Ok((1..=applying).map(book).collect()), cx);
        let entry = Activation {
            book: uuid(1),
            book_name: "Book 1".to_owned(),
            entry: 4,
            title: "Harbour".to_owned(),
            keys: Vec::new(),
        };
        chips.show_active_entries(vec![entry; active], cx);
        let choices = PromptChoices {
            prompts: vec![SystemPrompt {
                id: uuid(1),
                name: prompt.to_owned(),
                content: String::new(),
                builtin: true,
            }],
            linked: uuid(1),
            built_in: uuid(1),
            card: CardSlot::Linked,
            note: AuthorNote {
                text: note.to_owned(),
                depth: 4,
                at_top: false,
            },
            card_note: CardNote::None,
        };
        chips.show_prompt("session".to_owned(), Ok(choices), cx);
    }

    /// GPUI's test platform gives every letter one width, so this draws with the text system and
    /// the typeface of the app.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_apps_own_words_are_drawn_whole_in_a_normal_window() {
        fn role<Id>(id: Id) -> ChosenRole<Id> {
            ChosenRole {
                id: Some(id),
                name: None,
            }
        }
        let cast = |chips: &mut ComposerChips, cx: &mut Context<ComposerChips>| {
            let member = |number| CastMember {
                id: character(number),
                name: "Ada".to_owned(),
                talkativeness: 1.,
            };
            let group = ChosenGroup {
                cast: (1..=12).map(member).collect(),
                chat_mode: ChatMode::Directed,
                next_speaker: NextSpeaker::Nobody,
            };
            let chosen = Chosen {
                group: Some(group),
                ..Chosen::default()
            };
            show_session(chosen, (1, 2), ("Roleplay", ""), chips, cx);
        };
        let deleted = |chips: &mut ComposerChips, cx: &mut Context<ComposerChips>| {
            let chosen = Chosen {
                deleted: true,
                ..Chosen::default()
            };
            show_session(chosen, (12, 34), ("Assistant", "Be brief."), chips, cx);
        };
        let unreadable = |chips: &mut ComposerChips, cx: &mut Context<ComposerChips>| {
            let chosen = Chosen {
                character: role(character(9)),
                persona: role(PersonaId::from_uuid(uuid(9))),
                ..Chosen::default()
            };
            show_session(chosen, (3, 0), ("Roleplay", ""), chips, cx);
        };
        let cases: [(Show, [&str; 5]); 4] = [
            (
                |_, _| {},
                ["No character", "No persona", "No preset", "0", "No prompt"],
            ),
            (
                cast,
                ["Cast (12)", "No persona", "Default", "1\u{b7}2", "Roleplay"],
            ),
            (
                deleted,
                [
                    "Deleted",
                    "No persona",
                    "Default",
                    "12\u{b7}34",
                    "Assistant",
                ],
            ),
            (
                unreadable,
                ["Unreadable", "Unreadable", "Default", "3", "Roleplay"],
            ),
        ];

        let fonts = gpui_renderer_wgpu::CosmicTextSystem::new_without_system_fonts("Noto Sans");
        let dispatcher = gpui::TestDispatcher::new(0);
        let mut cx = TestAppContext::build_with_text_system(dispatcher, None, Arc::new(fonts));
        cx.update(|cx| crate::assets::register_fonts(cx))
            .expect("the typeface is registered");
        init(&mut cx);
        let mut cut = Vec::new();
        for (show, words) in cases {
            let (_, mut visual) = window_showing(show, None, NORMAL_WINDOW, &mut cx);
            for (kind, word) in ChipKind::ALL.into_iter().zip(words) {
                let run = gpui::TextRun {
                    len: word.len(),
                    font: gpui::Font {
                        weight: gpui::FontWeight::MEDIUM,
                        ..gpui::font("Noto Sans")
                    },
                    ..Default::default()
                };
                let whole = visual.update(|window, _| {
                    let text = window.text_system();
                    text.shape_line(word.into(), SECONDARY_SIZE, &[run], None)
                        .width
                });
                let selector: &str = chip_label_selector(kind, word).leak();
                let drawn = visual
                    .debug_bounds(selector)
                    .map(|bounds| bounds.size.width);
                if drawn.is_none_or(|drawn| drawn < whole) {
                    cut.push(format!("{word}: {drawn:?} of {whole:?}"));
                }
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    #[gpui::test]
    fn the_chips_and_their_menus_keep_their_layout_and_names(cx: &mut TestAppContext) {
        init(cx);
        let chips = chip_selectors();
        let menus = menu_selectors();
        let character = Some(ChipKind::Character);
        let sampling = Some(ChipKind::Sampling);
        let cases: [(&str, Show, Option<ChipKind>, &[String]); 9] = [
            ("loading", show_loading, None, &chips),
            ("failed", show_failed, None, &chips),
            ("deleted character", show_deleted, character, &menus),
            ("cast", show_cast, character, &menus),
            ("speaking cast", show_speaking_cast, character, &menus),
            ("sampling", show_presets, sampling, &menus),
            (
                "scrolling sampling",
                show_scrolling_presets,
                sampling,
                &menus,
            ),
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
            NewSamplingPreset, NewWorldBook, SamplingPreset, SystemPrompt, WorldBook,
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
                    ("down enter", Some(detach.clone())),
                    ("down space", Some(detach)),
                    // The last book is attached to every session, so it opens but does not toggle.
                    ("up enter", None),
                    ("up space", None),
                    ("up f2", Some(EditWorldBook(three))),
                    (duplicate, None),
                    (NEW_ITEM_KEYS, Some(NewWorldBook)),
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
    fn a_failed_reading_stays_said_until_its_own_reading_succeeds(cx: &mut TestAppContext) {
        fn unreadable<T>(message: &'static str) -> anyhow::Result<T> {
            Err(anyhow::Error::msg(message))
        }
        let chips = cx.new(|cx| ComposerChips::new(cx.focus_handle(), cx));
        let steps: [(&str, Show, Option<&str>); 9] = [
            (
                "the World books fail",
                |chips, cx| chips.show_world_books(unreadable("books"), cx),
                Some("books"),
            ),
            ("the characters land", show_deleted, Some("books")),
            (
                "another session's World books are read",
                |chips, cx| chips.forget_world_books(cx),
                Some("books"),
            ),
            (
                "the presets fail too",
                |chips, cx| chips.show_sampling(unreadable("presets"), cx),
                Some("presets"),
            ),
            ("the presets land", show_presets, Some("books")),
            (
                "a change is refused",
                |chips, cx| chips.fail("refused", cx),
                Some("refused"),
            ),
            ("the session is shown again", show_deleted, Some("books")),
            (
                "a change is refused and a reading fails after it",
                |chips, cx| {
                    chips.fail("refused", cx);
                    chips.show_world_books(unreadable("books"), cx);
                },
                Some("books"),
            ),
            (
                "the World books land",
                |chips, cx| chips.show_world_books(Ok(Vec::new()), cx),
                None,
            ),
        ];
        for (step, change, expected) in steps {
            chips.update(cx, change);
            let said = chips.read_with(cx, |chips, _| chips.error().map(str::to_owned));
            assert_eq!(said.as_deref(), expected, "{step}");
        }
    }
}
