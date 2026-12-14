//! The Library: the modal that browses authored objects, with a rail of kinds, a filterable grid
//! of portrait cards or list of rows, a detail panel for what the cursor is on, and editors that
//! open in place.
//!
//! The view owns what it displays and reports what it needs as an event.
//! [`AppView`](crate::app_view::AppView) opens it in a dialog, does the work and hands the result
//! back. Pictures are asked for only for the cards the grid draws.

mod actions;
mod answers;
mod browser;
mod cards;
mod character_editor;
mod colour_field;
mod context_editor;
mod detail;
mod draft_identity;
mod editing;
mod editor;
mod grid;
mod importing;
mod instruct_editor;
mod item_details;
mod items;
mod macro_editor;
mod opening;
mod persona_editor;
mod preset_form;
mod rail;
mod reasoning_editor;
mod regex_editor;
mod regex_list;
mod request;
mod row_list;
mod sampling_editor;
mod system_prompt_editor;
mod theme_colours;
mod theme_editor;
mod theme_list;
mod toolbar;
mod toolkit_colour;
mod turn_prompt_preview;
mod world_book_draft;
mod world_book_editor;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::{LibraryEntries, LibraryEntry};
use adamantine_app::data_operation::DataOperations;
use adamantine_app::import::ImportKind;
use adamantine_core::preset::PresetKind;
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Entity, EntityId, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, Hsla, Image, Pixels, Render, Role, ScrollHandle, SharedString, Size,
    Subscription, Window, actions, div, prelude::*, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use uuid::Uuid;

pub use self::actions::{Act, action_selector};
use self::browser::Browser;
pub(crate) use self::cards::{CardSource, CardStart};
pub use self::character_editor::{
    CHARACTER_EDITOR_ADD_GREETING_SELECTOR, CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR,
    CHARACTER_EDITOR_DEPTH_SELECTOR, CHARACTER_EDITOR_FIELDS_SELECTOR,
    CHARACTER_EDITOR_GREETINGS_SELECTOR, CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR,
    CHARACTER_EDITOR_PICTURE_SELECTOR, CHARACTER_EDITOR_PIN_SELECTOR, CHARACTER_EDITOR_SELECTOR,
    CharacterEditor, CharacterField, alternate_greeting_selector, remove_greeting_selector,
};
pub use self::colour_field::{
    colour_derived_selector, colour_error_selector, colour_field_selector,
};
pub use self::context_editor::{
    CONTEXT_EDITOR_EXPAND_SELECTOR, CONTEXT_EDITOR_SELECTOR, CONTEXT_EDITOR_STORY_SELECTOR,
    ContextEditor,
};
pub(crate) use self::detail::{DetailText, NO_DESCRIPTION, written};
pub(crate) use self::draft_identity::{RoleSave, RoleStart};
pub use self::editing::OnSaved;
use self::editing::OpenEditor;
pub(crate) use self::editing::{Arrival, DRAFT_NOT_SAVED, EditorRefused, EditorStart, Leave};
pub use self::editing::{BREADCRUMB_SELECTOR, EDITOR_BACK_SELECTOR};
pub(crate) use self::editor::{BadName, EditorId, Refusal};
pub use self::editor::{
    DraftHead, EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_ERROR_SELECTOR,
    EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR, editor_diagnostic_selector,
};
pub(crate) use self::grid::{
    CardGrid, CardGridHost, Layout, RING as GRID_RING, matching_positions, name_matches,
    picture_request, render_card_grid, request_pictures,
};
pub use self::importing::IMPORT_BACK_SELECTOR;
use self::importing::{HeldImport, OpenImport};
pub use self::instruct_editor::{
    INSTRUCT_EDITOR_SELECTOR, INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR,
    INSTRUCT_STOP_ADD_SELECTOR, INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR, InstructEditor,
    InstructField, instruct_field_selector, instruct_stop_remove_selector, instruct_stop_selector,
};
pub use self::item_details::{
    GLOBAL_PRESET_BADGES_SELECTOR, WORLD_BOOK_GLOBAL_SELECTOR, WORLD_BOOK_NOTE_SELECTOR,
};
pub use self::macro_editor::MacroEditor;
pub use self::persona_editor::{
    PERSONA_EDITOR_DESCRIPTION_SELECTOR, PERSONA_EDITOR_PICTURE_ERROR_SELECTOR,
    PERSONA_EDITOR_PICTURE_SELECTOR, PERSONA_EDITOR_SELECTOR, PersonaEditor,
};
pub(crate) use self::preset_form::GlobalDraft;
pub use self::reasoning_editor::{
    REASONING_EDITOR_PREFIX_SELECTOR, REASONING_EDITOR_SELECTOR, REASONING_EDITOR_SUFFIX_SELECTOR,
    ReasoningEditor,
};
pub(crate) use self::regex_editor::RegexDraft;
pub use self::regex_editor::{
    REGEX_EDITOR_ENABLED_SELECTOR, REGEX_EDITOR_PATTERN_ERROR_SELECTOR,
    REGEX_EDITOR_PATTERN_SELECTOR, REGEX_EDITOR_PREVIEW_SELECTOR,
    REGEX_EDITOR_REPLACEMENT_SELECTOR, REGEX_EDITOR_SAMPLE_SELECTOR, REGEX_EDITOR_SELECTOR,
    RegexEditor, regex_scope_selector, regex_target_selector,
};
use self::regex_list::RegexList;
pub use self::regex_list::{REGEX_ERROR_SELECTOR, regex_rule_switch_selector};
pub(crate) use self::request::{
    AnyPreset, Draft, ExportRequest, ItemId, LibraryRequest, Listing, Relists, RowItem, StoredList,
    with_preset_kind,
};
pub use self::row_list::RENAME_ERROR_SELECTOR;
pub(crate) use self::sampling_editor::PresetDraft;
pub use self::sampling_editor::{
    EDITOR_RESET_SELECTOR, EDITOR_SELECTOR, SamplingEditor, parameter_selector, slider_selector,
};
pub(crate) use self::system_prompt_editor::SystemPromptDraft;
pub use self::system_prompt_editor::SystemPromptEditorStart;
pub use self::theme_colours::THEME_COLOUR_FILTER_SELECTOR;
pub(crate) use self::theme_editor::{StoredThemeDraft, ThemeDraft};
pub use self::theme_editor::{
    THEME_EDITOR_MODE_SELECTOR, THEME_EDITOR_RESET_COLOURS_SELECTOR, THEME_EDITOR_SELECTOR,
    THEME_FILE_KEEP_EDITING_SELECTOR, THEME_FILE_NOTICE_SELECTOR, THEME_FILE_RELOAD_SELECTOR,
    ThemeEditor, theme_mode_selector,
};
pub(crate) use self::theme_list::{ThemeEditorStart, ThemeRequest};
pub use self::toolbar::GLOBAL_PRESET_RESTORE_DELETED_SELECTOR;
pub(crate) use self::turn_prompt_preview::{Pace, PreviewOutcome, PreviewWanted};
pub use self::turn_prompt_preview::{
    PreviewSourceKind, TURN_PROMPT_PREVIEW_SELECTOR, TURN_PROMPT_PREVIEW_SOURCE_SELECTOR,
    TURN_PROMPT_PREVIEW_TOKENS_SELECTOR, TurnPromptPreviewPane, source_option_selector,
};
pub(crate) use self::world_book_draft::{WorldBookDraft, entry_name};
pub use self::world_book_editor::{
    ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_ERROR_SELECTOR, ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR,
    ENTRY_EXPAND_SELECTOR, ENTRY_FILTER_SELECTOR, ENTRY_HINT_SELECTOR, ENTRY_KEYS_SELECTOR,
    ENTRY_ORDER_ERROR_SELECTOR, ENTRY_ORDER_SELECTOR, ENTRY_SECONDARY_KEYS_SELECTOR,
    ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EditorPart, NEW_ENTRY_SELECTOR,
    WorldBookEditor, entry_row_selector, key_chip_selector,
};
use crate::copy_feedback::Confirmation;
use crate::detail_panel::{self, CopiedBlock};
use crate::dialog_controls::{
    DIALOG_BORDER, close_button, dialog_size, inner_corner, tab_stop_focus,
};
use crate::import_view::file_drop_layer;
use crate::keyboard::{LIBRARY_CONTEXT, LIBRARY_DETAIL_VIEW_CONTEXT};
pub use crate::ordered_list::{
    handle_selector as ordered_handle_selector, row_selector as ordered_row_selector,
};
use crate::portrait::PortraitId;
use crate::portrait_card::CardState;
use crate::settings::SettingsStore;
use crate::settings_modal::Section;
use crate::theme::type_scale::HEADING_SIZE;

pub const LIBRARY_SELECTOR: &str = "library";
pub const CLOSE_SELECTOR: &str = "library-close";
pub const DETAIL_SELECTOR: &str = "library-detail";
pub const BACK_SELECTOR: &str = "library-back";
pub const CHANGE_PICTURE_SELECTOR: &str = "library-change-picture";
pub const PICTURE_ERROR_SELECTOR: &str = "library-picture-error";
pub const EMPTY_SELECTOR: &str = "library-empty";
pub const FIRST_MESSAGE_SELECTOR: &str = "library-first-message";
pub const NEW_SELECTOR: &str = "library-new";
pub const EMPTY_NEW_SELECTOR: &str = "library-empty-new";
pub const IMPORT_SELECTOR: &str = "library-import";
pub const FILTER_SELECTOR: &str = "library-filter";

/// The smallest the modal is drawn; it grows with the window and shrinks to fit a smaller one.
pub(crate) const DIALOG_MINIMUM_SIZE: Size<Pixels> = size(px(1000.), px(640.));
/// A modal narrower than this shows the detail panel as a view of its own.
const NARROW_BELOW: Pixels = px(820.);
const PADDING: Pixels = px(16.);
const GAP: Pixels = px(12.);
const HEADER_PADDING_Y: Pixels = px(12.);
const HEADER_GAP: Pixels = px(8.);
const DETAIL_WIDTH: Pixels = px(300.);
// The card's picture with its padding and border, so a card hugs the picture and widens by its
// border when it is selected.
const CARD_WIDTH_AT_REST: Pixels = px(90.);
const CARD_WIDTH_SELECTED: Pixels = px(92.);

actions!(
    library,
    [
        FocusFilter,
        CursorLeft,
        CursorRight,
        CursorUp,
        CursorDown,
        OpenCard,
        CloseDetail,
        NewItem,
        DuplicateItem,
        EditItem,
        DeleteItem,
        ToggleItem,
        ShowItemMenu,
        SaveDraft
    ]
);

/// A kind of object the Library can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Character,
    Persona,
    WorldBook,
    SamplingPreset,
    InstructPreset,
    ContextPreset,
    ReasoningPreset,
    SystemPrompt,
    RegexRule,
    Macro,
    Theme,
}

/// A kind shown as a grid of portrait cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CardKind {
    Character,
    Persona,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Character => "Characters",
            Self::Persona => "Personas",
            Self::WorldBook => "World books",
            Self::SamplingPreset => "Sampling presets",
            Self::InstructPreset => "Instruct presets",
            Self::ContextPreset => "Context presets",
            Self::ReasoningPreset => "Reasoning presets",
            Self::SystemPrompt => "System prompts",
            Self::RegexRule => "Regex rules",
            Self::Macro => "Macros",
            Self::Theme => "Themes",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::Persona => "persona",
            Self::WorldBook => "world-book",
            Self::SamplingPreset => "sampling-preset",
            Self::InstructPreset => "instruct-preset",
            Self::ContextPreset => "context-preset",
            Self::ReasoningPreset => "reasoning-preset",
            Self::SystemPrompt => "system-prompt",
            Self::RegexRule => "regex-rule",
            Self::Macro => "macro",
            Self::Theme => "theme",
        }
    }

    /// What the kind holds, as it is written within a sentence.
    fn plural(self) -> &'static str {
        match self {
            Self::Character => "characters",
            Self::Persona => "personas",
            Self::WorldBook => "World books",
            Self::SamplingPreset => "sampling presets",
            Self::InstructPreset => "instruct presets",
            Self::ContextPreset => "context presets",
            Self::ReasoningPreset => "reasoning presets",
            Self::SystemPrompt => "system prompts",
            Self::RegexRule => "regex rules",
            Self::Macro => "macros",
            Self::Theme => "themes",
        }
    }

    fn empty_label(self) -> String {
        format!("No {}", self.plural())
    }

    fn filter_label(self) -> String {
        format!("Filter {}", self.plural())
    }

    /// The kind of presets it lists, for the kinds that ship with built-ins (ADR-0029).
    fn preset_kind(self) -> Option<PresetKind> {
        match self {
            Self::InstructPreset => Some(PresetKind::Instruct),
            Self::ContextPreset => Some(PresetKind::Context),
            Self::ReasoningPreset => Some(PresetKind::Reasoning),
            Self::Character
            | Self::Persona
            | Self::WorldBook
            | Self::SamplingPreset
            | Self::SystemPrompt
            | Self::RegexRule
            | Self::Macro
            | Self::Theme => None,
        }
    }

    fn cards(self) -> Option<CardKind> {
        match self {
            Self::Character => Some(CardKind::Character),
            Self::Persona => Some(CardKind::Persona),
            Self::WorldBook
            | Self::SamplingPreset
            | Self::InstructPreset
            | Self::ContextPreset
            | Self::ReasoningPreset
            | Self::SystemPrompt
            | Self::RegexRule
            | Self::Macro
            | Self::Theme => None,
        }
    }
}

impl From<PresetKind> for Kind {
    fn from(kind: PresetKind) -> Self {
        match kind {
            PresetKind::Instruct => Self::InstructPreset,
            PresetKind::Context => Self::ContextPreset,
            PresetKind::Reasoning => Self::ReasoningPreset,
        }
    }
}

impl CardKind {
    fn kind(self) -> Kind {
        match self {
            Self::Character => Kind::Character,
            Self::Persona => Kind::Persona,
        }
    }
}

/// Names an object's card or row so headless tests can find it.
pub fn object_selector(kind: Kind, id: Uuid) -> String {
    format!("library-{}-{id}", kind.key())
}

/// Names a kind's rail entry so headless tests can find it.
pub fn rail_selector(kind: Kind) -> String {
    format!("library-rail-{}", kind.key())
}

/// Names a kind's count in the rail so headless tests can find it.
pub fn rail_count_selector(kind: Kind) -> String {
    format!("library-rail-count-{}", kind.key())
}

/// `1 session` or `N sessions`.
pub(crate) fn session_count(count: usize) -> String {
    match count {
        1 => "1 session".to_owned(),
        count => format!("{count} sessions"),
    }
}

/// How many sessions use a stored item, as a Library detail or a confirmation says it.
pub(crate) fn usage_label(count: usize) -> String {
    match count {
        0 => "Used by no sessions".to_owned(),
        count => format!("Used by {}", session_count(count)),
    }
}

fn chat_count_label(count: u32) -> String {
    match count {
        1 => "In 1 session".to_owned(),
        count => format!("In {count} sessions"),
    }
}

pub(crate) fn card_label<Id>(entry: &LibraryEntry<Id>) -> String {
    format!("{}, {}", entry.name, chat_count_label(entry.chat_count))
}

/// A picture of a grid's card, with its stored content key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PictureRequest {
    pub(crate) target: PortraitId,
    pub(crate) key: String,
}

/// Opens the editor of a listed object, filled from its row.
pub(crate) type OpenFromRow = Rc<dyn Fn(&mut Library, &mut Window, &mut Context<Library>)>;

#[derive(Clone)]
pub(crate) enum LibraryEvent {
    /// Open an editor from the rows once they show every change asked for before, unless another
    /// is asked for meanwhile. Answered by [`Library::open_stored`].
    OnceStored(OpenFromRow),
    /// The user chose another section: an editor asked for in the one before does not open.
    SectionChosen,
    LoadPictures(Vec<PictureRequest>),
    /// Ask the user for a new picture of this object and store it. Answered by
    /// [`Library::show_changed_picture`], [`Library::fail_picture_change`] or
    /// [`Library::cancel_picture_change`].
    ChangePicture(PortraitId),
    /// Ask for a picture for the character or persona draft of the editor form that is this
    /// entity with the platform's dialog. Answered by [`Library::draft_picture_chosen`] with the
    /// same entity, as the user may have left that draft for another before the picture is read.
    ChooseDraftPicture(EntityId),
    /// Read the card and open the editor on it. Answered by [`Library::open_card`], or by a toast
    /// when the card cannot be read.
    OpenCard(CardSource),
    /// Read the stored World book and open the editor on it. Answered by
    /// [`Library::open_world_book_editor`], or by a toast when the book cannot be read.
    EditWorldBook(Uuid),
    Change(LibraryRequest),
    /// Write a stored object to a file the user chooses, then toast its path.
    Export(ExportRequest),
    Theme(ThemeRequest),
    ThemeDraft(ThemeDraftRequest),
    /// The user is done with what brought them into the Library.
    Close,
    /// A window close that was held back for a draft may go ahead.
    CloseWindow,
    /// Settings that were held back for a draft may open.
    OpenSettings(Section),
    /// Import these dropped files into a new Import view, shown in place of the list.
    ImportFiles(Vec<PathBuf>),
    /// Ask for files with the platform's dialog and import each as what it holds, or as this
    /// kind where its content does not say.
    ChooseImportFiles(Option<ImportKind>),
    /// Render a turn prompt preview and hand it to its pane.
    TurnPromptPreview(PreviewWanted),
}

impl From<LibraryRequest> for LibraryEvent {
    fn from(request: LibraryRequest) -> Self {
        Self::Change(request)
    }
}

/// What the theme editor's draft asks of the window and the themes folder.
#[derive(Clone)]
pub(crate) enum ThemeDraftRequest {
    /// Show this theme object on the window in place of the configured theme.
    Preview(serde_json::Map<String, serde_json::Value>),
    /// The editor closed: show the configured theme again.
    EndPreview,
    /// Store the draft. Answered by [`Library::saved`] or [`Library::refused`].
    Save(EditorId, ThemeDraft),
}

struct PictureFailure {
    target: PortraitId,
    message: SharedString,
}

/// The Library's characters and personas, each entry under the [`PortraitId`] its card shows.
#[derive(Default)]
struct PortraitEntries {
    characters: Vec<LibraryEntry<PortraitId>>,
    personas: Vec<LibraryEntry<PortraitId>>,
}

impl PortraitEntries {
    fn of(entries: LibraryEntries) -> Self {
        Self {
            characters: portrait_entries(entries.characters),
            personas: portrait_entries(entries.personas),
        }
    }
}

/// `entries` under ids that tell a character from a persona, for a [`CardGrid`].
pub(crate) fn portrait_entries<Id: Into<PortraitId>, CardId: From<PortraitId>>(
    entries: Vec<LibraryEntry<Id>>,
) -> Vec<LibraryEntry<CardId>> {
    entries
        .into_iter()
        .map(|entry| LibraryEntry {
            id: CardId::from(entry.id.into()),
            name: entry.name,
            chat_count: entry.chat_count,
            about: entry.about,
            first_message: entry.first_message,
            picture_key: entry.picture_key,
        })
        .collect()
}

pub struct Library {
    entries: Result<PortraitEntries, String>,
    filter: Entity<InputState>,
    grid: CardGrid,
    detail_text: DetailText,
    /// The code block Copy in the detail panel that confirms the last copy, while it does.
    code_copied: Option<Confirmation<CopiedBlock>>,
    /// Whether the narrow layout shows the details instead of the grid.
    detail_view: bool,
    changing_picture: bool,
    picture_failure: Option<PictureFailure>,
    focus: FocusHandle,
    rail_focus: FocusHandle,
    rail_scroll: ScrollHandle,
    detail_focus: FocusHandle,
    back_focus: FocusHandle,
    browser: Browser,
    regex: RegexList,
    /// The bytes of each theme file as the themes were last listed.
    theme_contents: Rc<HashMap<PathBuf, Arc<[u8]>>>,
    editor: Option<OpenEditor>,
    import: Option<OpenImport>,
    /// The import waiting while the unsaved-changes guard asks about the draft.
    held_import: Option<HeldImport>,
    /// The files dragged from the platform, while they are over the Library.
    file_drag: Option<ExternalPaths>,
    data_operations: DataOperations,
    settings: Entity<SettingsStore>,
    /// The sample-conversation preview of the instruct, context or reasoning preset at the
    /// cursor.
    detail_preview: Entity<TurnPromptPreviewPane>,
    /// The preset `detail_preview` was last asked to show, so that moving the cursor to another
    /// is told from the same preset changing.
    previewed_preset: Option<Uuid>,
    _filter_subscription: Subscription,
    _rows_changed: Subscription,
    _settings_changed: Subscription,
    _detail_preview_wanted: Subscription,
}

impl EventEmitter<LibraryEvent> for Library {}

impl Focusable for Library {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Library {
    pub(crate) fn new(
        data_operations: DataOperations,
        settings: Entity<SettingsStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = Kind::Character;
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(kind.filter_label()));
        let filter_subscription = cx.subscribe(&filter, |library, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                library.refilter(cx);
            }
        });
        let rows_changed = cx.observe_in(&cx.entity(), window, |library, _, window, cx| {
            library.browser.close_orphaned_menu(window, cx);
            library.preview_selected_preset(cx);
        });
        let detail_preview = cx.new(|_| TurnPromptPreviewPane::read_only());
        let detail_preview_wanted =
            cx.subscribe(&detail_preview, |_, _, wanted: &PreviewWanted, cx| {
                cx.emit(LibraryEvent::TurnPromptPreview(wanted.clone()));
            });
        Self {
            entries: Ok(PortraitEntries::default()),
            filter,
            grid: CardGrid::new(cx),
            detail_text: DetailText::default(),
            code_copied: None,
            detail_view: false,
            changing_picture: false,
            picture_failure: None,
            focus: cx.focus_handle(),
            rail_focus: tab_stop_focus(cx),
            rail_scroll: ScrollHandle::new(),
            detail_focus: cx.focus_handle(),
            back_focus: cx.focus_handle().tab_stop(true),
            browser: Browser::new(kind, cx),
            regex: RegexList::new(cx),
            theme_contents: Rc::default(),
            editor: None,
            import: None,
            held_import: None,
            file_drag: None,
            data_operations,
            _settings_changed: cx.observe(&settings, |_, _, cx| cx.notify()),
            settings,
            detail_preview,
            previewed_preset: None,
            _filter_subscription: filter_subscription,
            _rows_changed: rows_changed,
            _detail_preview_wanted: detail_preview_wanted,
        }
    }

    pub(crate) fn filter_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    /// Shows the stored characters and personas, or why they could not be read.
    fn load(&mut self, entries: anyhow::Result<LibraryEntries>, cx: &mut Context<Self>) {
        self.entries = entries
            .map(PortraitEntries::of)
            .map_err(|error| format!("{error:#}"));
        if let Ok(PortraitEntries {
            characters,
            personas,
        }) = &self.entries
        {
            self.grid.drop_changed_pictures(characters);
            self.grid.drop_changed_pictures(personas);
        }
        // The rows do not wait for these, so a selection among them is left alone.
        match self.browser.kind.cards() {
            Some(_) => self.refilter(cx),
            None => cx.notify(),
        }
    }

    /// The section the Library shows, which an editor open in it belongs to.
    pub fn kind(&self) -> Kind {
        self.browser.kind
    }

    /// The accessible labels of the cards the grid lists, in order.
    pub fn card_labels(&self) -> Vec<String> {
        self.listed_labels()
    }

    /// The filter field's name, which is also its placeholder.
    pub fn filter_label(&self) -> String {
        self.browser.kind.filter_label()
    }

    /// How many objects of `kind` are stored, unless they could not be read.
    fn stored_count(&self, kind: Kind) -> Option<usize> {
        let entries = || self.entries.as_ref().ok();
        match kind {
            Kind::Character => Some(entries()?.characters.len()),
            Kind::Persona => Some(entries()?.personas.len()),
            _ => Some(self.browser.stored(kind).ok()?.len()),
        }
    }

    pub fn selected_portrait(&self) -> Option<&PortraitId> {
        self.selected().map(|entry| &entry.id)
    }

    /// The picture shown for the object, once it has arrived.
    pub fn picture(&self, portrait: &PortraitId) -> Option<&Arc<Image>> {
        self.grid.picture(portrait)
    }

    /// Why the last picture change of the selected object failed.
    pub fn picture_error(&self) -> Option<&str> {
        let selected = self.selected_target()?;
        self.picture_failure
            .as_ref()
            .filter(|failure| failure.target == selected)
            .map(|failure| failure.message.as_ref())
    }

    pub(crate) fn show_changed_picture(
        &mut self,
        stored: PictureRequest,
        picture: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        self.grid.replace_picture(stored, picture);
        self.changing_picture = false;
        cx.notify();
    }

    pub(crate) fn fail_picture_change(
        &mut self,
        target: PortraitId,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.picture_failure = Some(PictureFailure {
            target,
            message: message.into(),
        });
        self.changing_picture = false;
        cx.notify();
    }

    pub(crate) fn cancel_picture_change(&mut self, cx: &mut Context<Self>) {
        self.changing_picture = false;
        cx.notify();
    }

    fn change_picture(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selected_target() else {
            return;
        };
        self.changing_picture = true;
        self.picture_failure = None;
        cx.emit(LibraryEvent::ChangePicture(target));
        cx.notify();
    }

    fn selected(&self) -> Option<&LibraryEntry<PortraitId>> {
        self.cursor_card()
    }

    /// Whether there is a card or a row at the cursor.
    fn has_selection(&self) -> bool {
        self.selected().is_some() || self.browser.selected().is_some()
    }

    fn selected_target(&self) -> Option<PortraitId> {
        self.browser
            .kind
            .cards()
            .and(self.selected_portrait().cloned())
    }

    /// Makes a new object of the kind on show, as the New button and its key ask.
    fn new_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.browser.kind {
            Kind::Character => self.new_character(Arrival::List, window, cx),
            Kind::Persona => self.new_persona(window, cx),
            Kind::WorldBook => {
                self.new_world_book(Arrival::List, window, cx);
            }
            Kind::SamplingPreset => {
                self.open_preset_draft(PresetDraft::default(), Arrival::List, window, cx);
            }
            Kind::InstructPreset => self.new_global_preset(PresetKind::Instruct, window, cx),
            Kind::ContextPreset => self.new_global_preset(PresetKind::Context, window, cx),
            Kind::ReasoningPreset => self.new_global_preset(PresetKind::Reasoning, window, cx),
            Kind::SystemPrompt => self.new_system_prompt(window, cx),
            Kind::RegexRule => {
                self.open_regex_draft(RegexDraft::default(), Arrival::List, window, cx);
            }
            Kind::Macro => self.new_macro(Arrival::List, window, cx),
            Kind::Theme => self.new_theme(window, cx),
        }
    }

    /// Moves the cursor, or removes it. Leaving an object dismisses the failure it showed.
    fn set_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        let left = self.selected_target();
        self.grid.place_cursor(cursor);
        let entered = self.selected_target();
        if left == entered {
            return;
        }
        if self
            .picture_failure
            .as_ref()
            .is_some_and(|failure| Some(&failure.target) == left.as_ref())
        {
            self.picture_failure = None;
        }
        self.detail_text = DetailText::of(self.selected(), cx);
        cx.notify();
    }

    /// Lists what the filter keeps, with the cursor on the first of them.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().to_string();
        self.set_cursor(None, cx);
        if self.browser.kind.cards().is_some() {
            let kept = matching_positions(self.all_cards(), &query);
            self.grid.list(kept);
            self.set_cursor((!self.grid.is_empty()).then_some(0), cx);
        }
        self.browser.filter(query, cx);
        cx.notify();
    }

    pub(crate) fn switch_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_kind(kind);
        if self.browser.kind == kind {
            return;
        }
        // The cursor points into the old kind's entries, so it goes before the kind does.
        self.set_cursor(None, cx);
        self.settle_list(cx);
        self.browser.show_kind(kind);
        self.filter.update(cx, |filter, cx| {
            filter.set_value("", window, cx);
            filter.set_placeholder(kind.filter_label(), window, cx);
        });
        self.refilter(cx);
    }

    /// Shows the list of `kind` with the focus in its filter, unless an editor or an import that
    /// this must not replace is open. Returns whether it did.
    pub(crate) fn browse(
        &mut self,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.holds_editor_or_import() {
            return false;
        }
        self.switch_kind(kind, window, cx);
        self.focus_filter(window, cx);
        true
    }

    /// Ends whatever was in progress in the list, as the user moves on from it.
    fn settle_list(&mut self, cx: &mut Context<Self>) {
        self.browser.settle(cx);
        self.regex.error = None;
    }

    fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An open editor has taken the filter off screen, except for the one of its own.
        match self.editor::<WorldBookEditor>() {
            Some(editor) => {
                editor.update(cx, |editor, cx| editor.focus_filter(window, cx));
                return;
            }
            None if self.editor.is_some() => {
                cx.propagate();
                return;
            }
            None => {}
        }
        self.detail_view = false;
        window.focus(&self.filter_focus(cx), cx);
        cx.notify();
    }

    /// The focus of what the kind's entries are shown in: the card grid, or a row list. The
    /// Library's own for a kind that holds nothing, which shows no entries to focus.
    fn items_focus(&self) -> &FocusHandle {
        match self.browser.kind.cards() {
            _ if self.stored_count(self.browser.kind) == Some(0) => &self.focus,
            Some(_) => self.grid.focus(),
            None => self.browser.row_focus(),
        }
    }

    /// Leaves the narrow layout's full-width details view and focuses what the kind's entries
    /// are shown in, or the Library itself when the kind has none.
    pub(crate) fn close_detail_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail_view = false;
        window.focus(self.items_focus(), cx);
        cx.notify();
    }

    /// Keeps the focused control on screen when the window's width changes the layout, or nothing is
    /// left at the cursor to show the details of.
    fn adapt_layout(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        let in_details = self.detail_focus.contains_focused(window, cx);
        if !self.has_selection() {
            self.detail_view = false;
            if in_details {
                window.focus(&self.filter_focus(cx), cx);
            }
        } else if layout == Layout::Narrow {
            if in_details {
                self.detail_view = true;
            }
        } else if std::mem::take(&mut self.detail_view) && self.back_focus.is_focused(window) {
            window.focus(self.items_focus(), cx);
        }
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .flex_shrink_0()
            .gap(HEADER_GAP)
            .px(PADDING)
            .py(HEADER_PADDING_Y)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_size(HEADING_SIZE)
                    .font_semibold()
                    .child("Library"),
            )
            .child(div().flex_1())
            .child(self.close_button(cx.theme().muted_foreground, cx))
    }

    fn close_button(&self, color: Hsla, cx: &Context<Self>) -> impl IntoElement + use<> {
        div().debug_selector(|| CLOSE_SELECTOR.to_owned()).child(
            close_button("library-close", color).on_click(cx.listener(|library, _, window, cx| {
                if library.editor.is_some() {
                    library.request_leave(Leave::CloseLibrary, window, cx);
                } else if library.import.is_some() {
                    library.leave_import(Leave::CloseLibrary, window, cx);
                } else {
                    window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
                }
            })),
        )
    }

    /// The rail, the filtered cards or rows, and the details of the one at the cursor.
    fn browser(
        &self,
        width: Pixels,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let corner = inner_corner(cx);
        if layout == Layout::Narrow && self.detail_view {
            return div()
                .id("library-detail-view")
                .key_context(LIBRARY_DETAIL_VIEW_CONTEXT)
                .on_action(cx.listener(|library, _: &CloseDetail, window, cx| {
                    library.close_detail_view(window, cx);
                }))
                .size_full()
                .child(
                    self.details(Layout::Narrow, window, cx)
                        .w_full()
                        .border_l_0()
                        .rounded_bl(corner),
                )
                .into_any_element();
        }
        let detail_width = match layout {
            Layout::Wide => DETAIL_WIDTH,
            Layout::Narrow => px(0.),
        };
        let items_width =
            (width - DIALOG_BORDER * 2. - rail::WIDTH - PADDING * 2. - detail_width).max(px(0.));
        h_flex()
            .size_full()
            .items_start()
            .child(self.rail(corner, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(PADDING)
                    .gap(GAP)
                    .child(self.toolbar(layout, cx))
                    .child(self.items(items_width, layout, cx)),
            )
            .when(layout == Layout::Wide, |body| {
                body.child(self.details(Layout::Wide, window, cx))
            })
            .into_any_element()
    }

    /// The cards or rows of the kind, in a column `width` wide.
    fn items(&self, width: Pixels, layout: Layout, cx: &Context<Self>) -> AnyElement {
        let kind = self.browser.kind;
        if self.stored_count(kind) == Some(0) {
            return self.empty_kind(cx).into_any_element();
        }
        let list = match kind.cards() {
            Some(cards) => {
                render_card_grid(self, cards, width + GRID_RING * 2., layout, cx).into_any_element()
            }
            None => self.row_list(width, layout, cx),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            // Lines the cards or rows up with the toolbar, outside the space their focus ring
            // reserves.
            .m(-GRID_RING)
            .on_action(cx.listener(|library, _: &EditItem, window, cx| {
                let act = match library.browser.kind {
                    Kind::WorldBook
                    | Kind::SamplingPreset
                    | Kind::InstructPreset
                    | Kind::ContextPreset
                    | Kind::ReasoningPreset
                    | Kind::SystemPrompt => Act::Rename,
                    Kind::Character
                    | Kind::Persona
                    | Kind::RegexRule
                    | Kind::Macro
                    | Kind::Theme => Act::Edit,
                };
                library.act(act, window, cx);
            }))
            .on_action(cx.listener(|library, _: &DeleteItem, window, cx| {
                library.act(Act::Delete, window, cx);
            }))
            .child(list)
            .into_any_element()
    }

    /// The detail panel in `layout`, empty without anything at the cursor. In the narrow layout, a
    /// view of its own, the details start with Back.
    fn details(&self, layout: Layout, window: &Window, cx: &Context<Self>) -> Div {
        let panel = detail_panel::column(DETAIL_WIDTH, cx)
            .track_focus(&self.detail_focus)
            .rounded_br(inner_corner(cx));
        let kind = self.browser.kind;
        let described = match kind.cards() {
            Some(_) => self.selected().map(|entry| {
                let selector = object_selector(kind, entry.id.uuid());
                (selector, self.card_details(entry, window, cx))
            }),
            None => self.browser.selected().map(|item| {
                let mut contents = vec![detail_panel::heading(item.name()).into_any_element()];
                contents.extend(self.item_details(item, window, cx));
                (item.selector(kind), contents)
            }),
        };
        let Some((selector, mut contents)) = described else {
            return panel;
        };
        if layout == Layout::Narrow {
            contents.insert(0, self.detail_back(cx).into_any_element());
        }
        // Without its own id every object would share one scroll position.
        let scroll = SharedString::from(format!("{selector}-details"));
        panel
            .debug_selector(|| DETAIL_SELECTOR.to_owned())
            .child(detail_panel::scrolled(scroll, contents))
            .child(self.action_bar(cx))
    }
}

impl CardGridHost for Library {
    type Id = PortraitId;

    fn card_grid(&self) -> &CardGrid {
        &self.grid
    }

    fn card_grid_mut(&mut self) -> &mut CardGrid {
        &mut self.grid
    }

    fn stored_cards(&self) -> Result<&[LibraryEntry<PortraitId>], &str> {
        let entries = self.entries.as_ref().map_err(String::as_str)?;
        Ok(match self.browser.kind.cards() {
            Some(CardKind::Character) => &entries.characters,
            Some(CardKind::Persona) => &entries.personas,
            None => &[],
        })
    }

    fn card_element_selector(&self, kind: CardKind, id: &PortraitId) -> String {
        object_selector(kind.kind(), id.uuid())
    }

    fn card_width(&self, state: CardState) -> Pixels {
        match state {
            CardState::Rest => CARD_WIDTH_AT_REST,
            CardState::Selected | CardState::Picked => CARD_WIDTH_SELECTED,
        }
    }

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        self.set_cursor(cursor, cx);
    }

    /// Selects the card, and in the narrow layout shows its details.
    fn open_card(
        &mut self,
        position: usize,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.grid.entry(self.all_cards(), position).is_none() {
            return;
        }
        self.set_cursor(Some(position), cx);
        match layout {
            Layout::Narrow => {
                self.detail_view = true;
                window.focus(&self.back_focus, cx);
            }
            Layout::Wide => window.focus(self.grid.focus(), cx),
        }
        cx.notify();
    }

    fn show_card_menu(
        &mut self,
        position: usize,
        at: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_card_menu(position, at, window, cx);
    }

    fn load_card_pictures(&mut self, requests: Vec<PictureRequest>, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::LoadPictures(requests));
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Size { width, height } = dialog_size(DIALOG_MINIMUM_SIZE, window, cx);
        let layout = if width < NARROW_BELOW {
            Layout::Narrow
        } else {
            Layout::Wide
        };
        self.adapt_layout(layout, window, cx);

        let overlay = self.drop_overlay(window, cx);
        let content = match (&self.editor, &self.import) {
            (Some(editor), _) => div()
                .size_full()
                .p(PADDING)
                .child(self.editor_view(editor, cx))
                .into_any_element(),
            (None, Some(import)) => div()
                .size_full()
                .p(PADDING)
                .child(self.import_page(import, cx))
                .into_any_element(),
            (None, None) => v_flex()
                .size_full()
                .child(self.header(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.browser(width, layout, window, cx)),
                )
                .into_any_element(),
        };

        v_flex()
            .id("library")
            .debug_selector(|| LIBRARY_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label("Library")
            .key_context(LIBRARY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|library, _: &FocusFilter, window, cx| {
                library.focus_filter(window, cx);
            }))
            .on_action(cx.listener(|library, _: &NewItem, window, cx| {
                if library.holds_editor_or_import() {
                    cx.propagate();
                } else {
                    library.new_item(window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, window, cx| {
                if library.holds_editor_or_import() {
                    cx.propagate();
                } else {
                    library.act(Act::Duplicate, window, cx);
                }
            }))
            .on_drag_move(
                cx.listener(|library, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    library.file_drag_moved(event, cx);
                }),
            )
            .relative()
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .child(file_drop_layer({
                let library = cx.weak_entity();
                move |window, cx| {
                    library
                        .update(cx, |library, cx| library.files_dropped(window, cx))
                        .ok();
                }
            }))
            .child(self.browser.menu.clone())
            .child(content)
            .children(overlay)
    }
}
