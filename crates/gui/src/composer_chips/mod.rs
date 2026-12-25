//! The composer footer's chips: the per-session switches.
//!
//! Each chip shows the current choice and opens a menu of the choices. The view owns
//! what it displays and reports the user's pick as a [`ChipEvent`].
//! [`AppView`](crate::app_view::AppView) stores the change and calls [`ComposerChips::show`]
//! with what is now on record, so a refused change snaps back.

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

use adamantine_app::characters::CharacterEntry;
use adamantine_app::prompt::Activation;
use adamantine_app::session_prompt::PromptChoices;
use adamantine_app::worldbooks::SessionBook;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use adamantine_core::system_prompt::SystemPrompt;
use gpui::{
    Anchor, AnyElement, App, Context, Div, EventEmitter, FocusHandle, Image,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Render, SharedString, Stateful,
    Styled, Window, container_query, deferred, div, prelude::FluentBuilder as _, px,
};

use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, Icon, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;
use uuid::Uuid;

use self::menu::{Menu, MenuState};
use self::note::NoteEditor;
pub use self::note::{
    PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR, PROMPT_CARD_NOTE_SELECTOR,
    PROMPT_DEPTH_ERROR_SELECTOR, PROMPT_DEPTH_SELECTOR, PROMPT_EACH_SPEAKER_NOTE,
    PROMPT_NOTE_EXPAND_SELECTOR, PROMPT_NOTE_SELECTOR,
};
pub use self::prompt::{
    PROMPT_CARD_LINE_SELECTOR, PROMPT_EDIT_CHARACTER_SELECTOR, PROMPT_NEW_SELECTOR,
    prompt_duplicate_selector, prompt_edit_selector, prompt_option_selector,
};
pub use self::roles::{CHARACTER_NEW_SELECTOR, character_edit_selector, character_option_selector};
pub use self::sampling::{
    SAMPLING_NEW_SELECTOR, SamplingChoices, sampling_duplicate_selector, sampling_edit_selector,
    sampling_option_selector,
};
pub use self::world_books::{
    ACTIVE_ENTRIES_SELECTOR, WORLD_BOOK_NEW_SELECTOR, active_entry_open_selector,
    world_book_edit_selector, world_book_every_session_selector, world_book_option_selector,
};
use crate::feedback_line::{Tone, feedback_line};
use crate::theme::{self, type_scale::SECONDARY_SIZE};
use crate::tooltip::tooltipped;

pub const SAMPLING_CHIP_SELECTOR: &str = "sampling-chip";
const ERROR_SELECTOR: &str = "composer-chips-error";
pub const PROMPT_CHIP_SELECTOR: &str = "prompt-chip";
pub const WORLD_BOOKS_CHIP_SELECTOR: &str = "world-books-chip";
/// Names the open menu's surface.
pub const CHIP_MENU_SELECTOR: &str = "chip-menu";
/// Names the check of the checked row of the open menu.
pub const CHECKED_CHOICE_SELECTOR: &str = "chip-menu-checked-choice";

const NO_OPEN_CHAT: &str = "No session is open";
pub(crate) const PRESETS_UNLISTED: &str = "The sampling presets cannot be listed";
const PROMPTS_UNLISTED: &str = "The system prompts cannot be listed";
const PROMPTS_LOADING: &str = "The system prompts are loading";
const NO_SYSTEM_PROMPT: &str = "No prompt";
const NO_SAMPLING_PRESET: &str = "No preset";
const WORLD_BOOKS_UNLISTED: &str = "The World books cannot be listed";
const CHARACTERS_LOADING: &str = "The characters are loading";
const WORLD_BOOKS_LOADING: &str = "The World books are loading";
/// The gap between a chip and the menu that opens above it.
const MENU_OFFSET: Pixels = px(9.);
/// The toolkit's popover keeps this far inside the window, moving over its trigger if it must.
const POPOVER_WINDOW_MARGIN: Pixels = px(8.);
const NAME_LINE_HEIGHT: Pixels = px(19.);
const SECOND_LINE_HEIGHT: Pixels = px(16.);
const TEXT_LINES_GAP: Pixels = px(1.);
const MENU_PORTRAIT_WIDTH: Pixels = px(24.);
/// The narrowest row whose chips show their labels, which has room for the app's own names, such as
/// "Default" and "Assistant". In a narrower one every chip shows just its icon, as does Open
/// Settings in the failure line over the composer.
pub(crate) const LABELLED_ROW_MIN_WIDTH: Pixels = px(360.);
const CHIP_HEIGHT: Pixels = px(28.);
const CHIP_RADIUS: Pixels = px(8.);
const CHIP_PADDING_X: Pixels = px(3.);
const CHIP_CONTENT_GAP: Pixels = px(3.);
const CHIP_ICON_SIZE: Pixels = px(16.);
const CHIP_CHEVRON_SIZE: Pixels = px(10.);
const NOTE_MARK_SIZE: Pixels = px(6.);
const CHIP_LABEL_OPACITY: f32 = 0.85;
/// The width of a chip that shows its icon and a chevron, with its padding.
const CHIP_MENU_ICON_WIDTH: Pixels = px(39.);
const CHIP_ROW_GAP: Pixels = px(6.);
const LABEL_MAX_WIDTH: Pixels = px(160.);
const WORLD_BOOKS_LABEL_MAX_WIDTH: Pixels = px(84.);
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
    WorldBooks,
    Sampling,
    Prompt,
}

impl ChipKind {
    /// The chips left to right, which is also their Tab order.
    pub const ALL: [Self; 3] = [Self::WorldBooks, Self::Sampling, Self::Prompt];

    fn title(self) -> &'static str {
        match self {
            Self::Sampling => "Sampling preset",
            Self::WorldBooks => "World books",
            Self::Prompt => "Prompt",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Sampling => SAMPLING_CHIP_SELECTOR,
            Self::WorldBooks => WORLD_BOOKS_CHIP_SELECTOR,
            Self::Prompt => PROMPT_CHIP_SELECTOR,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Sampling => IconName::SlidersHorizontal,
            Self::WorldBooks => IconName::BookOpen,
            Self::Prompt => IconName::FileText,
        }
    }
}

/// What a chip can do now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChipState {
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
    /// The editor of the stored character, from its row in the replacement menu or from
    /// the card line or card note of a Prompt menu, which name the card read for its session.
    EditStoredCharacter(CharacterId),
    /// The editor of a new, unsaved character, from the replacement menu.
    NewCharacter,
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

/// The stored characters that may replace a deleted one, and their pictures. One without a
/// picture draws a monogram.
struct Replacements {
    characters: Vec<CharacterEntry>,
    pictures: HashMap<CharacterId, Arc<Image>>,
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
    /// Whether storing it failed, so that the menu, or closing the window, hands it over again.
    failed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuTarget {
    Chip(ChipKind),
    ReplaceCharacter,
}

/// The menu on screen.
struct OpenMenu {
    target: MenuTarget,
    state: MenuState,
    /// What the user is editing in a Prompt menu.
    note: Option<NoteEditor>,
}

pub struct ComposerChips {
    composer_focus: FocusHandle,
    /// In the order of [`ChipKind::ALL`].
    focus: [FocusHandle; ChipKind::ALL.len()],
    /// Held only while the open session's character is deleted.
    replacements: Loadable<Replacements>,
    session_open: bool,
    character_deleted: bool,
    replacement_focus: FocusHandle,
    replacement_top: Rc<Cell<Option<Pixels>>>,
    labelled_widths: [Rc<Cell<Option<Pixels>>>; ChipKind::ALL.len()],
    sampling_loading: bool,
    /// The presets, or why they could not be listed, which disables the Sampling preset chip.
    /// They belong to no session, so they stay on offer while the next session's link is read.
    sampling: Result<SamplingChoices, SharedString>,
    /// Every stored book as the open session sees it.
    world_books: Loadable<Vec<SessionBook>>,
    /// The open session's Active entries, in injection order.
    active: Vec<Activation>,
    prompt: Loadable<SessionPrompt>,
    /// The last note handed over for each session, in the order of handing over.
    pending_notes: Vec<PendingNote>,
    /// Why the last change asked for from a chip was refused, until [`Self::forget_refusal`] or a
    /// reading that fails.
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
            replacements: Loadable::Loading { failed: None },
            session_open: false,
            character_deleted: false,
            replacement_focus: cx.focus_handle(),
            replacement_top: Default::default(),
            labelled_widths: Default::default(),
            sampling_loading: false,
            sampling: Ok(SamplingChoices::default()),
            world_books: Loadable::Loading { failed: None },
            active: Vec::new(),
            prompt: Loadable::Loading { failed: None },
            pending_notes: Vec::new(),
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
        match self.menu.as_ref()?.target {
            MenuTarget::Chip(kind) => Some(kind),
            MenuTarget::ReplaceCharacter => None,
        }
    }

    pub fn characters(&self) -> &[CharacterEntry] {
        self.replacements
            .loaded()
            .map_or(&[], |replacements| &replacements.characters)
    }

    /// The sampling presets on offer, or `None` when they could not be listed.
    pub fn sampling(&self) -> Option<&SamplingChoices> {
        self.sampling.as_ref().ok()
    }

    /// The World books on offer, or `None` while they are read or when they could not be listed.
    pub fn world_books(&self) -> Option<&[SessionBook]> {
        self.world_books.loaded().map(Vec::as_slice)
    }

    /// What is said under the chips: why the last change was refused, else why the first chip that
    /// could not read its choices could not.
    pub fn error(&self) -> Option<&str> {
        self.refused
            .as_ref()
            .or(self.replacements.failure())
            .or(self.sampling.as_ref().err())
            .or(self.world_books.failure())
            .or(self.prompt.failure())
            .map(SharedString::as_ref)
    }

    /// The message of a failed reading, which takes the place of a refused change's.
    fn reading_failed(&mut self, error: &anyhow::Error) -> SharedString {
        self.refused = None;
        format!("{error:#}").into()
    }

    /// What the chip tells: the choice's name, or for World books how many apply and how many
    /// entries are active, or why there is nothing to tell. The chip may draw less of it.
    pub fn label(&self, kind: ChipKind) -> SharedString {
        if self.session_open
            && let Some(unread) = self.unread_reason(kind)
        {
            return unread.into();
        }
        match kind {
            ChipKind::Sampling => self
                .sampling()
                .and_then(SamplingChoices::active_preset)
                .map_or_else(
                    || NO_SAMPLING_PRESET.into(),
                    |preset| preset.name.clone().into(),
                ),
            ChipKind::WorldBooks => {
                world_books::label(self.applying_world_books(), self.active.len()).into()
            }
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
        if self.is_loading(kind) {
            return None;
        }
        match kind {
            ChipKind::Sampling => self.sampling().map(|_| self.label(kind)),
            ChipKind::WorldBooks => {
                self.world_books()?;
                Some(self.applying_world_books().to_string().into())
            }
            ChipKind::Prompt => self.prompt().map(|choices| {
                linked_prompt(choices).map_or_else(
                    || NO_SYSTEM_PROMPT.into(),
                    |prompt| prompt.name.clone().into(),
                )
            }),
        }
    }

    /// Shows no preset as the session's, for while the presets of another session are read.
    pub(crate) fn forget_active_sampling(&mut self, cx: &mut Context<Self>) {
        self.sampling_loading = true;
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
        self.sampling_loading = false;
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
                self.pending_notes.retain(|pending| {
                    pending.session_id != session_id || pending.note != choices.note
                });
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
        self.session_open
            && match kind {
                ChipKind::WorldBooks => self.world_books.is_loading(),
                ChipKind::Prompt => self.prompt.is_loading(),
                ChipKind::Sampling => self.sampling_loading,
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

    pub(crate) fn show_session(
        &mut self,
        open: bool,
        deleted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.character_deleted && !deleted && self.replacement_focus.is_focused(window) {
            window.focus(&self.composer_focus, cx);
        }
        self.session_open = open;
        self.character_deleted = deleted;
        if !deleted {
            self.replacements = Loadable::Loading { failed: None };
        }
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Replaces the characters on offer in place of the deleted one.
    pub fn show(
        &mut self,
        characters: Vec<CharacterEntry>,
        pictures: HashMap<CharacterId, Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        self.replacements = Loadable::Loaded(Replacements {
            characters,
            pictures,
        });
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows why the characters that may replace the deleted one could not be listed.
    pub fn show_unavailable(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.replacements = Loadable::Failed(message.into());
        self.refused = None;
        self.close_disabled_menu(cx);
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.refused = Some(message.into());
        cx.notify();
    }

    /// Drops why the last change was refused, once one is stored or the session is shown anew.
    pub(crate) fn forget_refusal(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        cx.notify();
    }

    fn new_menu(
        &self,
        target: MenuTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OpenMenu {
        let note = self
            .prompt
            .loaded()
            .filter(|_| target == MenuTarget::Chip(ChipKind::Prompt))
            .map(|prompt| {
                let pending = self
                    .pending_notes
                    .iter()
                    .find(|pending| pending.session_id == prompt.session_id);
                let note = pending.map_or(&prompt.choices.note, |pending| &pending.note);
                let mut editor = NoteEditor::new(prompt.session_id.clone(), note, window, cx);
                editor.retry = pending.is_some_and(|pending| pending.failed);
                editor
            });
        OpenMenu {
            target,
            state: MenuState::new(self.contents(target, cx).as_ref(), window, cx),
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
            let focus = match menu.target {
                MenuTarget::Chip(kind) => self.focus(kind),
                MenuTarget::ReplaceCharacter => &self.replacement_focus,
            };
            window.focus(focus, cx);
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
        target: MenuTarget,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open {
            self.drop_menu(cx);
            let menu = self.new_menu(target, window, cx);
            window.focus(&menu.state.view.focus_handle(cx), cx);
            self.menu = Some(menu);
        } else if self.menu.as_ref().is_some_and(|menu| menu.target == target) {
            self.drop_menu(cx);
        }
        cx.notify();
    }

    fn close_disabled_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.as_ref().is_some_and(|menu| match menu.target {
            MenuTarget::Chip(kind) => self.disabled_reason(kind).is_some(),
            MenuTarget::ReplaceCharacter => self.replacements.loaded().is_none(),
        }) {
            self.drop_menu(cx);
        }
    }

    pub fn replacement_open(&self) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|menu| menu.target == MenuTarget::ReplaceCharacter)
    }

    pub(crate) fn character_deleted(&self) -> bool {
        self.character_deleted
    }

    pub(crate) fn replacement_button(
        &self,
        button: Button,
        this: gpui::WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let button = focus_button(button, &self.replacement_focus, window, cx);
        let unavailable = match &self.replacements {
            Loadable::Loading { .. } => Some(CHARACTERS_LOADING.into()),
            Loadable::Loaded(_) => None,
            Loadable::Failed(reason) => Some(reason.clone()),
        };
        if let Some(reason) = unavailable {
            return tooltipped(
                "replacement-unavailable",
                Some(reason.clone()),
                div().child(button.disabled(true).accessibility_label(reason.clone())),
            )
            .into_any_element();
        }
        let top = self.replacement_top.clone();
        div()
            .on_children_prepainted(move |bounds, _, _| {
                top.set(bounds.first().map(|bounds| bounds.top()));
            })
            .child(self.menu_trigger(
                MenuTarget::ReplaceCharacter,
                button.aria_expanded(self.replacement_open()),
                self.replacement_top.clone(),
                this,
                cx,
            ))
            .into_any_element()
    }

    fn focus(&self, kind: ChipKind) -> &FocusHandle {
        &self.focus[kind as usize]
    }

    fn disabled_reason(&self, kind: ChipKind) -> Option<&'static str> {
        if !self.session_open {
            return Some(NO_OPEN_CHAT);
        }
        self.unread_reason(kind)
    }

    /// Why the choices of the chip are not known, in an open session.
    fn unread_reason(&self, kind: ChipKind) -> Option<&'static str> {
        match kind {
            ChipKind::Sampling => self.sampling.is_err().then_some(PRESETS_UNLISTED),
            ChipKind::WorldBooks => self
                .world_books
                .missing(WORLD_BOOKS_LOADING, WORLD_BOOKS_UNLISTED),
            ChipKind::Prompt => self.prompt.missing(PROMPTS_LOADING, PROMPTS_UNLISTED),
        }
    }

    fn contents(&self, target: MenuTarget, cx: &App) -> Option<Menu> {
        match target {
            MenuTarget::ReplaceCharacter => self.replacements.loaded().map(roles::menu),
            MenuTarget::Chip(kind) => self.chip_contents(kind, cx),
        }
    }

    fn chip_contents(&self, kind: ChipKind, cx: &App) -> Option<Menu> {
        match kind {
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
        if self.disabled_reason(kind).is_some() {
            ChipState::Disabled
        } else if self.open_menu_kind() == Some(kind) {
            ChipState::Open
        } else {
            ChipState::Closed
        }
    }

    /// The chips in one row of `width`, which alone decides where each of them is and whether they
    /// show their labels.
    fn row(&self, width: Pixels, window: &Window, cx: &Context<Self>) -> Div {
        let row = h_flex().w_full().justify_end().gap(CHIP_ROW_GAP);
        if !self.session_open {
            return row;
        }
        let labelled = width >= LABELLED_ROW_MIN_WIDTH;
        // Reserve the World books label's maximum before budgeting the other two labels, so
        // a count change can only move the left edge of the World books chip.
        let right_label_max = ((width
            - CHIP_ROW_GAP * 2.
            - (CHIP_MENU_ICON_WIDTH + CHIP_CONTENT_GAP) * 3.
            - WORLD_BOOKS_LABEL_MAX_WIDTH)
            / 2.)
            .min(LABEL_MAX_WIDTH);
        row.children(ChipKind::ALL.map(|kind| {
            let max_label = if kind == ChipKind::WorldBooks {
                WORLD_BOOKS_LABEL_MAX_WIDTH
            } else {
                right_label_max
            };
            self.chip(kind, labelled.then_some(max_label), window, cx)
        }))
    }

    fn chip(
        &self,
        kind: ChipKind,
        max_label: Option<Pixels>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let name = SharedString::from(format!("{}: {}", kind.title(), self.label(kind)));
        let state = self.chip_state(kind);
        let label = max_label.zip(self.drawn_label(kind));
        let noted = kind == ChipKind::Prompt
            && self
                .prompt()
                .is_some_and(|choices| !choices.note.is_blank());
        let loading = self.is_loading(kind);
        let face = chip_face(kind, label, noted, state, cx);
        let top = self.chip_tops[kind as usize].clone();
        let width = self.labelled_widths[kind as usize].clone();
        let held = max_label
            .zip(width.get())
            .filter(|_| loading)
            .map(|(max_label, held)| held.min(max_label + CHIP_MENU_ICON_WIDTH + CHIP_CONTENT_GAP));
        let trigger = self
            .chip_button(kind, name.clone(), state, face, window, cx)
            .when_some(held, |button, width| button.w(width));
        let control = if state == ChipState::Disabled {
            trigger.into_any_element()
        } else {
            self.menu_trigger(
                MenuTarget::Chip(kind),
                trigger,
                top.clone(),
                cx.entity().downgrade(),
                cx,
            )
        };
        let chip = div()
            .flex_none()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(bounds) = bounds.first() {
                    top.set(Some(bounds.top()));
                    if max_label.is_some() && !loading {
                        width.set(Some(bounds.size.width));
                    }
                }
            })
            .child(control);
        tooltipped(
            kind.selector(),
            (state != ChipState::Open).then_some(name),
            chip,
        )
    }

    /// A chip with a menu, which a disabled one cannot open.
    fn chip_button(
        &self,
        kind: ChipKind,
        name: SharedString,
        state: ChipState,
        face: Div,
        window: &Window,
        cx: &App,
    ) -> Button {
        let open = state == ChipState::Open;
        let disabled = state == ChipState::Disabled;
        let button = Button::new(kind.selector())
            .ghost()
            .h(CHIP_HEIGHT)
            .px(CHIP_PADDING_X)
            .rounded(CHIP_RADIUS)
            .when(open, |button| button.bg(cx.theme().accent))
            .accessibility_label(name)
            .aria_expanded(open)
            .disabled(disabled)
            .child(face);
        focus_button(button, self.focus(kind), window, cx)
    }

    fn menu_trigger(
        &self,
        target: MenuTarget,
        button: Button,
        top: Rc<Cell<Option<Pixels>>>,
        this: gpui::WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let (id, anchor) = match target {
            MenuTarget::Chip(kind) => (kind.selector(), Anchor::BottomRight),
            MenuTarget::ReplaceCharacter => ("replace-character", Anchor::BottomLeft),
        };
        let open = self.menu.as_ref().is_some_and(|menu| menu.target == target);
        let popover = Popover::new(id)
            .anchor(anchor)
            .offset(MENU_OFFSET)
            // The menu draws its own surface.
            .appearance(false)
            .open(open)
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |chips, cx| {
                        chips.menu_toggled(target, *open, window, cx);
                    })
                    .ok();
                }
            })
            .trigger(button);
        let menu = self.menu.as_ref().filter(|_| open);
        let Some((menu, contents)) = menu.zip(self.contents(target, cx)) else {
            return popover.into_any_element();
        };
        let view = menu.state.view.clone();
        let focus = view.focus_handle(cx);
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

fn focus_button(button: Button, focus: &FocusHandle, window: &Window, cx: &App) -> Button {
    theme::focus_ring(
        button.track_focus(focus).focus_ring(false),
        focus.is_focused(window) && window.last_input_was_keyboard(),
        cx,
    )
}

/// What a chip shows: the icon of its kind, marked with a dot when `noted`, `label` if it has room
/// for one, and for a chip with a menu a chevron that points up while the menu is open.
fn chip_face(
    kind: ChipKind,
    label: Option<(Pixels, SharedString)>,
    noted: bool,
    state: ChipState,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let disabled = state == ChipState::Disabled;
    let label_color = if disabled {
        muted
    } else {
        theme.foreground.opacity(CHIP_LABEL_OPACITY)
    };
    let chevron = match state {
        ChipState::Open => IconName::ChevronUp,
        ChipState::Disabled | ChipState::Closed => IconName::ChevronDown,
    };
    h_flex()
        .min_w_0()
        .gap(CHIP_CONTENT_GAP)
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .child(
                    Icon::new(kind.icon())
                        .size(CHIP_ICON_SIZE)
                        .text_color(muted),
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
        .when_some(label, |face, (max_width, label)| {
            face.child(
                div()
                    .debug_selector(|| chip_label_selector(kind, &label))
                    .max_w(max_width)
                    .min_w_0()
                    .truncate()
                    .text_size(SECONDARY_SIZE)
                    .font_medium()
                    .text_color(label_color)
                    .child(label),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .debug_selector(move || chip_chevron_selector(kind, state == ChipState::Open))
                .child(Icon::new(chevron).size(CHIP_CHEVRON_SIZE).text_color(muted)),
        )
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The error floats under the chips, so that saying it moves neither the composer nor the
        // messages.
        let error = self
            .session_open
            .then(|| self.error())
            .flatten()
            .map(|error| {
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
        let row = container_query(move |row, window, cx| {
            this.update(cx, |chips, cx| chips.row(row.width, window, cx))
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

    type Show = fn(&mut ComposerChips, &mut Context<ComposerChips>);
    /// Keys and what they report.
    type Press = (&'static str, Option<ChipEvent>);

    /// The chips at the bottom right of a window, as the composer places them, below the button
    /// that replaces a deleted character.
    struct Host(Entity<ComposerChips>);

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let smallest = window.viewport_size().width <= px(SMALLEST_WINDOW.0);
            let row = if smallest { SMALLEST_ROW } else { NORMAL_ROW };
            let chips = self.0.read(cx);
            let replacement = chips.character_deleted().then(|| {
                let choose = Button::new("choose").label("Choose");
                chips.replacement_button(choose, self.0.downgrade(), window, cx)
            });
            v_flex()
                .size_full()
                .justify_end()
                .items_end()
                .pb(px(40.))
                .px(px(16.))
                .children(replacement)
                .child(div().w(row).child(self.0.clone()))
        }
    }

    fn uuid(number: u128) -> Uuid {
        Uuid::from_u128(number)
    }

    /// Offers one preset per name, with the second linked to the session.
    fn show_presets_named(
        names: &[&str],
        chips: &mut ComposerChips,
        cx: &mut Context<ComposerChips>,
    ) {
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

    fn show_no_books(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        chips.show_world_books(Ok(Vec::new()), cx);
    }

    fn show_prompts(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let prompt = |number: u128, name: &str| SystemPrompt {
            id: uuid(number),
            name: name.to_owned(),
            content: String::new(),
            builtin: number == 1,
        };
        let note = |text: &str| AuthorNote {
            text: text.to_owned(),
            depth: 4,
        };
        let choices = PromptChoices {
            prompts: vec![prompt(1, "Assistant"), prompt(2, "Muse")],
            linked: uuid(2),
            built_in: uuid(1),
            card: CardSlot::Overridden {
                id: CharacterId::from_uuid(uuid(1)),
                character: "Ada Lovelace".to_owned(),
            },
            note: note(""),
            card_note: CardNote::Card {
                id: CharacterId::from_uuid(uuid(1)),
                note: note("Be brief."),
            },
        };
        chips.show_prompt("session".to_owned(), Ok(choices), cx);
    }

    fn show_ready(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        show_books(chips, cx);
        show_presets(chips, cx);
        show_prompts(chips, cx);
    }

    fn show_failed(chips: &mut ComposerChips, cx: &mut Context<ComposerChips>) {
        let unreadable = || anyhow::Error::msg("The list cannot be read");
        chips.show_sampling(Err(unreadable()), cx);
        chips.show_world_books(Err(unreadable()), cx);
        chips.show_prompt("session".to_owned(), Err(unreadable()), cx);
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
        chips.update_in(&mut visual, |chips, window, cx| {
            chips.show_session(true, false, window, cx);
            show(chips, cx);
        });
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        if let Some(kind) = open {
            chips.update_in(&mut visual, |chips, window, cx| {
                chips.menu_toggled(MenuTarget::Chip(kind), true, window, cx);
            });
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
            "Sampling preset",
            "World books in this session",
            "Prompt",
            CHECKED_CHOICE_SELECTOR,
        ];
        let rows = (1..=3).map(uuid).flat_map(|id| {
            [
                sampling_option_selector(id),
                sampling_edit_selector(id),
                sampling_duplicate_selector(id),
                world_book_option_selector(id),
                world_book_every_session_selector(id),
                world_book_edit_selector(id),
                prompt_option_selector(id),
                prompt_edit_selector(id),
                prompt_duplicate_selector(id),
            ]
        });
        let below = [
            SAMPLING_NEW_SELECTOR,
            WORLD_BOOK_NEW_SELECTOR,
            ACTIVE_ENTRIES_SELECTOR,
            "Active in last turn (1)",
            "world-book-active-open-0",
            PROMPT_NEW_SELECTOR,
            PROMPT_CARD_LINE_SELECTOR,
            PROMPT_EDIT_CHARACTER_SELECTOR,
            PROMPT_NOTE_SELECTOR,
            PROMPT_DEPTH_SELECTOR,
            PROMPT_CARD_NOTE_SELECTOR,
            PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR,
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
    async fn the_replacement_button_waits_for_the_characters(cx: &mut TestAppContext) {
        init(cx);
        let (chips, mut visual) = window_showing(show_ready, None, NORMAL_WINDOW, cx);
        let choose = "Button \"Choose\" expanded=false".to_owned();
        let loading = format!("Button \"{CHARACTERS_LOADING}\"");

        chips.update_in(&mut visual, |chips, window, cx| {
            chips.show_session(true, true, window, cx);
        });
        let told = announced(&mut visual);
        assert!(
            told.contains(&loading) && !told.contains(&choose),
            "{told:?}"
        );

        chips.update(&mut visual, |chips, cx| {
            chips.show(Vec::new(), HashMap::new(), cx);
        });
        let told = announced(&mut visual);
        assert!(
            told.contains(&choose) && !told.contains(&loading),
            "{told:?}"
        );
    }

    #[gpui::test]
    fn the_chips_and_their_menus_keep_their_layout_and_names(cx: &mut TestAppContext) {
        init(cx);
        let chips = chip_selectors();
        let menus = menu_selectors();
        let sampling = Some(ChipKind::Sampling);
        let cases: [(&str, Show, Option<ChipKind>, &[String]); 8] = [
            (
                "loading",
                ComposerChips::forget_active_sampling,
                None,
                &chips,
            ),
            ("ready", show_ready, None, &chips),
            ("failed", show_failed, None, &chips),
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
            (
                "no world books",
                show_no_books,
                Some(ChipKind::WorldBooks),
                &menus,
            ),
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

    #[gpui::test]
    fn a_change_in_active_entries_leaves_the_world_books_count_and_layout_in_place(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let (chips, mut visual) = window_showing(
            |chips, cx| {
                show_ready(chips, cx);
                chips.show_active_entries(Vec::new(), cx);
            },
            None,
            NORMAL_WINDOW,
            cx,
        );
        let places = |visual: &mut VisualTestContext| {
            ChipKind::ALL.map(|kind| place(kind.selector(), visual))
        };
        let before = places(&mut visual);
        chips.update(&mut visual, show_books);
        visual.run_until_parked();
        let after = places(&mut visual);
        assert_eq!(before, after);
        assert!(place(&chip_label_selector(ChipKind::WorldBooks, "2"), &mut visual).is_some());
        assert!(announced(&mut visual).iter().any(|line| {
            line.contains("World books: 2 in this session, 1 entry active in the last turn")
        }));
    }

    #[gpui::test]
    fn a_label_disappears_while_loading_and_its_chip_keeps_its_width(cx: &mut TestAppContext) {
        init(cx);
        let (chips, mut visual) = window_showing(show_prompts, None, NORMAL_WINDOW, cx);
        let before = place(PROMPT_CHIP_SELECTOR, &mut visual).expect("the chip is drawn");
        let label = chip_label_selector(ChipKind::Prompt, "Muse");
        assert!(place(&label, &mut visual).is_some());
        chips.update(&mut visual, ComposerChips::forget_prompt);
        visual.run_until_parked();
        assert!(place(&label, &mut visual).is_none());
        assert_eq!(place(PROMPT_CHIP_SELECTOR, &mut visual), Some(before));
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
            DuplicateSamplingPreset, DuplicateSystemPrompt, EditSamplingPreset, EditSystemPrompt,
            EditWorldBook, NewSamplingPreset, NewSystemPrompt, NewWorldBook, SamplingPreset,
            SystemPrompt, WorldBook,
        };
        init(cx);
        let [one, two, three] = [1, 2, 3].map(uuid);
        let edit = "down f2";
        let duplicate: &str = format!("down {DUPLICATE_ITEM_KEYS}").leak();
        let detach = WorldBook {
            id: one,
            attached: false,
        };
        // Enter, F2 and the like do nothing before a row is highlighted, the arrows go round and
        // pass over an unreadable card, and a focused button keeps Enter to itself.
        let cases: [(Show, ChipKind, &[Press]); 4] = [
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
                show_no_books,
                ChipKind::WorldBooks,
                &[
                    (NEW_ITEM_KEYS, Some(NewWorldBook)),
                    ("tab enter", Some(NewWorldBook)),
                ],
            ),
            (
                show_prompts,
                ChipKind::Prompt,
                &[
                    ("enter", None),
                    ("down enter", Some(SystemPrompt(one))),
                    ("down space", None),
                    (edit, Some(EditSystemPrompt(one))),
                    (duplicate, Some(DuplicateSystemPrompt(one))),
                    (NEW_ITEM_KEYS, Some(NewSystemPrompt)),
                    ("down tab enter", Some(EditSystemPrompt(one))),
                    ("down tab tab enter", Some(DuplicateSystemPrompt(one))),
                    ("down tab tab tab tab tab enter", Some(NewSystemPrompt)),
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
        type Step = fn(&mut ComposerChips, &mut Window, &mut Context<ComposerChips>);
        fn unreadable<T>(message: &'static str) -> anyhow::Result<T> {
            Err(anyhow::Error::msg(message))
        }
        let chips = cx.new(|cx| ComposerChips::new(cx.focus_handle(), cx));
        let visual = cx.add_empty_window();
        let steps: [(&str, Step, Option<&str>); 9] = [
            (
                "the World books fail",
                |chips, _, cx| chips.show_world_books(unreadable("books"), cx),
                Some("books"),
            ),
            (
                "the characters land",
                |chips, _, cx| chips.show(Vec::new(), HashMap::new(), cx),
                Some("books"),
            ),
            (
                "another session's World books are read",
                |chips, _, cx| chips.forget_world_books(cx),
                Some("books"),
            ),
            (
                "the presets fail too",
                |chips, _, cx| chips.show_sampling(unreadable("presets"), cx),
                Some("presets"),
            ),
            (
                "the presets land",
                |chips, _, cx| show_presets(chips, cx),
                Some("books"),
            ),
            (
                "a change is refused",
                |chips, _, cx| chips.fail("refused", cx),
                Some("refused"),
            ),
            (
                "a change is stored",
                |chips, _, cx| chips.forget_refusal(cx),
                Some("books"),
            ),
            (
                "a change is refused and a reading fails after it",
                |chips, _, cx| {
                    chips.fail("refused", cx);
                    chips.show_world_books(unreadable("books"), cx);
                },
                Some("books"),
            ),
            (
                "the World books land",
                |chips, _, cx| chips.show_world_books(Ok(Vec::new()), cx),
                None,
            ),
        ];
        for (step, change, expected) in steps {
            visual.update(|window, cx| {
                chips.update(cx, |chips, cx| change(chips, window, cx));
            });
            let said = chips.read_with(visual, |chips, _| chips.error().map(str::to_owned));
            assert_eq!(said.as_deref(), expected, "{step}");
        }
    }
}
