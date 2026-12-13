//! The Library: the modal that browses authored objects, with a rail of kinds, a filterable grid
//! of portrait cards or list of rows, a detail panel for what the cursor is on, and editors that
//! open in place.
//!
//! The view owns what it displays and reports what it needs as an event.
//! [`AppView`](crate::app_view::AppView) opens it in a dialog, does the work and hands the result
//! back. Pictures are asked for only for the cards the grid draws.

mod card_deleting;
mod cards;
mod character_editing;
mod character_editor;
mod colour_field;
mod context_editor;
mod detail;
mod draft_identity;
mod editing;
mod global_preset_detail;
mod global_preset_list;
mod grid;
mod importing;
mod instruct_editor;
mod macro_detail;
mod macro_editor;
mod macro_list;
mod persona_editing;
mod persona_editor;
mod preset_detail;
mod preset_form;
mod preset_list;
mod rail;
mod reasoning_editor;
mod regex_detail;
mod regex_editor;
mod regex_list;
mod row_list;
mod sampling_editor;
mod system_prompt_editor;
mod system_prompts;
mod theme_colours;
mod theme_detail;
mod theme_editor;
mod theme_list;
mod toolbar;
mod toolkit_colour;
mod turn_prompt_preview;
mod world_book_detail;
mod world_book_draft;
mod world_book_editing;
mod world_book_editor;
mod world_book_list;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::{LibraryEntries, LibraryEntry};
use adamantine_app::data_operation::DataOperations;
use adamantine_app::import::ImportKind;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Entity, EntityId, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, Hsla, Image, Pixels, Render, Role, ScrollHandle, SharedString, Size,
    Subscription, Window, actions, div, prelude::*, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use uuid::Uuid;

pub(crate) use self::character_editor::CharacterSave;
pub use self::character_editor::{
    CHARACTER_EDITOR_ADD_GREETING_SELECTOR, CHARACTER_EDITOR_CANCEL_SELECTOR,
    CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR, CHARACTER_EDITOR_DEPTH_SELECTOR,
    CHARACTER_EDITOR_ERROR_SELECTOR, CHARACTER_EDITOR_FIELDS_SELECTOR,
    CHARACTER_EDITOR_GREETINGS_SELECTOR, CHARACTER_EDITOR_NAME_ERROR_SELECTOR,
    CHARACTER_EDITOR_NAME_SELECTOR, CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR,
    CHARACTER_EDITOR_PICTURE_SELECTOR, CHARACTER_EDITOR_PIN_SELECTOR,
    CHARACTER_EDITOR_SAVE_SELECTOR, CHARACTER_EDITOR_SELECTOR, CharacterEditor, CharacterField,
    alternate_greeting_selector, remove_greeting_selector,
};
pub use self::colour_field::{
    colour_derived_selector, colour_error_selector, colour_field_selector,
};
pub use self::context_editor::{
    CONTEXT_EDITOR_CANCEL_SELECTOR, CONTEXT_EDITOR_ERROR_SELECTOR, CONTEXT_EDITOR_EXPAND_SELECTOR,
    CONTEXT_EDITOR_NAME_SELECTOR, CONTEXT_EDITOR_SAVE_SELECTOR, CONTEXT_EDITOR_SELECTOR,
    CONTEXT_EDITOR_STORY_SELECTOR, ContextEditor,
};
pub(crate) use self::detail::{DetailText, NO_DESCRIPTION, written};
pub(crate) use self::draft_identity::RoleSave;
use self::editing::OpenEditor;
pub(crate) use self::editing::{Arrival, EditorId, EditorRefused, EditorStart, Leave};
pub use self::editing::{BREADCRUMB_SELECTOR, EDITOR_BACK_SELECTOR, editor_diagnostic_selector};
pub use self::global_preset_detail::{
    GLOBAL_PRESET_BADGES_SELECTOR, GLOBAL_PRESET_DELETE_SELECTOR, GLOBAL_PRESET_DUPLICATE_SELECTOR,
    GLOBAL_PRESET_EDIT_SELECTOR, GLOBAL_PRESET_EXPORT_SELECTOR, GLOBAL_PRESET_RESTORE_SELECTOR,
};
use self::global_preset_list::PresetShelf;
pub use self::global_preset_list::{
    GLOBAL_PRESET_RENAME_ERROR_SELECTOR, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR,
    global_preset_row_selector,
};
pub(crate) use self::global_preset_list::{GlobalDraft, GlobalPresetChange, LibraryPreset};
pub(crate) use self::grid::{
    CardGrid, CardGridHost, CardMove, Layout, RING as GRID_RING, column_count, matching_positions,
    moved, name_matches, render_card_grid,
};
pub use self::importing::IMPORT_BACK_SELECTOR;
use self::importing::{HeldImport, OpenImport};
pub use self::instruct_editor::{
    INSTRUCT_EDITOR_CANCEL_SELECTOR, INSTRUCT_EDITOR_ERROR_SELECTOR, INSTRUCT_EDITOR_NAME_SELECTOR,
    INSTRUCT_EDITOR_SAVE_SELECTOR, INSTRUCT_EDITOR_SELECTOR,
    INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR, INSTRUCT_STOP_ADD_SELECTOR,
    INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR, InstructEditor, InstructField, instruct_field_selector,
    instruct_stop_remove_selector, instruct_stop_selector,
};
pub(crate) use self::macro_editor::MacroDraft;
use self::macro_list::MacroList;
pub(crate) use self::macro_list::MacroRequest;
pub(crate) use self::persona_editor::PersonaSave;
pub use self::persona_editor::{
    PERSONA_EDITOR_CANCEL_SELECTOR, PERSONA_EDITOR_DESCRIPTION_SELECTOR,
    PERSONA_EDITOR_ERROR_SELECTOR, PERSONA_EDITOR_NAME_ERROR_SELECTOR,
    PERSONA_EDITOR_NAME_SELECTOR, PERSONA_EDITOR_PICTURE_ERROR_SELECTOR,
    PERSONA_EDITOR_PICTURE_SELECTOR, PERSONA_EDITOR_SAVE_SELECTOR, PERSONA_EDITOR_SELECTOR,
    PersonaEditor,
};
pub use self::preset_detail::{
    PRESET_DELETE_SELECTOR, PRESET_DUPLICATE_SELECTOR, PRESET_EDIT_SELECTOR,
};
use self::preset_list::PresetList;
pub use self::preset_list::{PRESET_RENAME_ERROR_SELECTOR, preset_row_selector};
pub use self::reasoning_editor::{
    REASONING_EDITOR_CANCEL_SELECTOR, REASONING_EDITOR_ERROR_SELECTOR,
    REASONING_EDITOR_NAME_SELECTOR, REASONING_EDITOR_PREFIX_SELECTOR,
    REASONING_EDITOR_SAVE_SELECTOR, REASONING_EDITOR_SELECTOR, REASONING_EDITOR_SUFFIX_SELECTOR,
    ReasoningEditor,
};
pub use self::regex_detail::{
    REGEX_DELETE_SELECTOR, REGEX_DUPLICATE_SELECTOR, REGEX_EDIT_SELECTOR,
};
pub(crate) use self::regex_editor::RegexDraft;
pub use self::regex_editor::{
    REGEX_EDITOR_CANCEL_SELECTOR, REGEX_EDITOR_ENABLED_SELECTOR, REGEX_EDITOR_ERROR_SELECTOR,
    REGEX_EDITOR_NAME_SELECTOR, REGEX_EDITOR_PATTERN_ERROR_SELECTOR, REGEX_EDITOR_PATTERN_SELECTOR,
    REGEX_EDITOR_PREVIEW_SELECTOR, REGEX_EDITOR_REPLACEMENT_SELECTOR, REGEX_EDITOR_SAMPLE_SELECTOR,
    REGEX_EDITOR_SAVE_SELECTOR, REGEX_EDITOR_SELECTOR, RegexEditor, regex_scope_selector,
    regex_target_selector,
};
use self::regex_list::RegexList;
pub use self::regex_list::{
    REGEX_ERROR_SELECTOR, regex_rule_row_selector, regex_rule_switch_selector,
};
pub(crate) use self::sampling_editor::PresetDraft;
pub use self::sampling_editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_SELECTOR, EDITOR_RESET_SELECTOR,
    EDITOR_SAVE_SELECTOR, EDITOR_SELECTOR, SamplingEditor, parameter_selector, slider_selector,
};
pub use self::system_prompt_editor::{SystemPromptEditorStart, SystemPromptSaved};
use self::system_prompts::SystemPromptList;
pub(crate) use self::system_prompts::SystemPromptRequest;
pub use self::theme_colours::THEME_COLOUR_FILTER_SELECTOR;
pub use self::theme_detail::{THEME_DUPLICATE_SELECTOR, THEME_EDIT_SELECTOR};
pub(crate) use self::theme_editor::ThemeDraft;
pub use self::theme_editor::{
    THEME_EDITOR_CANCEL_SELECTOR, THEME_EDITOR_ERROR_SELECTOR, THEME_EDITOR_MODE_SELECTOR,
    THEME_EDITOR_NAME_ERROR_SELECTOR, THEME_EDITOR_NAME_SELECTOR,
    THEME_EDITOR_RESET_COLOURS_SELECTOR, THEME_EDITOR_SAVE_SELECTOR, THEME_EDITOR_SELECTOR,
    THEME_FILE_KEEP_EDITING_SELECTOR, THEME_FILE_NOTICE_SELECTOR, THEME_FILE_RELOAD_SELECTOR,
    ThemeEditor, theme_mode_selector,
};
use self::theme_list::ThemeList;
pub(crate) use self::theme_list::{ThemeEditorStart, ThemeRequest};
pub(crate) use self::turn_prompt_preview::{Pace, PreviewOutcome, PreviewWanted};
pub use self::turn_prompt_preview::{
    PreviewSourceKind, TURN_PROMPT_PREVIEW_SELECTOR, TURN_PROMPT_PREVIEW_SOURCE_SELECTOR,
    TURN_PROMPT_PREVIEW_TOKENS_SELECTOR, TurnPromptPreviewPane, source_option_selector,
};
pub use self::world_book_detail::{
    WORLD_BOOK_DELETE_SELECTOR, WORLD_BOOK_DUPLICATE_SELECTOR, WORLD_BOOK_EDIT_SELECTOR,
    WORLD_BOOK_EXPORT_SELECTOR, WORLD_BOOK_GLOBAL_SELECTOR, WORLD_BOOK_NOTE_SELECTOR,
};
pub(crate) use self::world_book_draft::{WorldBookDraft, entry_name};
pub use self::world_book_editor::{
    ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_ERROR_SELECTOR, ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR,
    ENTRY_EXPAND_SELECTOR, ENTRY_FILTER_SELECTOR, ENTRY_HINT_SELECTOR, ENTRY_KEYS_SELECTOR,
    ENTRY_ORDER_ERROR_SELECTOR, ENTRY_ORDER_SELECTOR, ENTRY_SECONDARY_KEYS_SELECTOR,
    ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EditorPart, NEW_ENTRY_SELECTOR,
    WORLD_BOOK_EDITOR_CANCEL_SELECTOR, WORLD_BOOK_EDITOR_ERROR_SELECTOR,
    WORLD_BOOK_EDITOR_NAME_ERROR_SELECTOR, WORLD_BOOK_EDITOR_NAME_SELECTOR,
    WORLD_BOOK_EDITOR_SAVE_SELECTOR, WorldBookEditor, entry_row_selector, key_chip_selector,
};
use self::world_book_list::WorldBookList;
pub use self::world_book_list::{WORLD_BOOK_RENAME_ERROR_SELECTOR, world_book_row_selector};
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
use crate::row_menu::RowMenu;
use crate::settings::SettingsStore;
use crate::settings_modal::Section;
use crate::theme::type_scale::HEADING_SIZE;

pub const LIBRARY_SELECTOR: &str = "library";
pub const CLOSE_SELECTOR: &str = "library-close";
pub const DETAIL_SELECTOR: &str = "library-detail";
pub const BACK_SELECTOR: &str = "library-back";
pub const CHANGE_PICTURE_SELECTOR: &str = "library-change-picture";
/// The details' Edit… of the character at the cursor.
pub const CHARACTER_EDIT_SELECTOR: &str = "library-character-edit";
/// The details' Duplicate of the character at the cursor.
pub const CHARACTER_DUPLICATE_SELECTOR: &str = "library-character-duplicate";
/// The details' Edit… of the persona at the cursor.
pub const PERSONA_EDIT_SELECTOR: &str = "library-persona-edit";
/// The details' Duplicate of the persona at the cursor.
pub const PERSONA_DUPLICATE_SELECTOR: &str = "library-persona-duplicate";
/// The details' Delete of the character at the cursor.
pub const CHARACTER_DELETE_SELECTOR: &str = "library-character-delete";
/// The details' Delete of the persona at the cursor.
pub const PERSONA_DELETE_SELECTOR: &str = "library-persona-delete";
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
/// Between the cards of a grid, across and down.
pub(crate) const GRID_CARD_GAP: Pixels = GAP;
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
        RenameItem,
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
            Self::Theme => "themes",
        }
    }

    fn empty_label(self) -> &'static str {
        match self {
            Self::Character => "No characters",
            Self::Persona => "No personas",
            Self::WorldBook => "No World books",
            Self::SamplingPreset => "No sampling presets",
            Self::InstructPreset => "No instruct presets",
            Self::ContextPreset => "No context presets",
            Self::ReasoningPreset => "No reasoning presets",
            Self::SystemPrompt => "No system prompts",
            Self::RegexRule => "No regex rules",
            Self::Macro => "No macros",
            Self::Theme => "No themes",
        }
    }

    fn filter_label(self) -> &'static str {
        match self {
            Self::Character => "Filter characters",
            Self::Persona => "Filter personas",
            Self::WorldBook => "Filter World books",
            Self::SamplingPreset => "Filter sampling presets",
            Self::InstructPreset => "Filter instruct presets",
            Self::ContextPreset => "Filter context presets",
            Self::ReasoningPreset => "Filter reasoning presets",
            Self::SystemPrompt => "Filter system prompts",
            Self::RegexRule => "Filter regex rules",
            Self::Macro => "Filter macros",
            Self::Theme => "Filter themes",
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

impl CardKind {
    fn kind(self) -> Kind {
        match self {
            Self::Character => Kind::Character,
            Self::Persona => Kind::Persona,
        }
    }
}

/// Names an object's grid card so headless tests can find it.
pub fn card_selector(kind: Kind, id: Uuid) -> String {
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

/// How many sessions use a stored item, as a Library detail or a confirmation says it.
pub(crate) fn usage_label(count: usize) -> String {
    match count {
        0 => "Used by no sessions".to_owned(),
        1 => "Used by 1 session".to_owned(),
        count => format!("Used by {count} sessions"),
    }
}

fn chat_count_label(count: u32) -> String {
    match count {
        1 => "In 1 session".to_owned(),
        count => format!("In {count} sessions"),
    }
}

fn card_label<Id>(entry: &LibraryEntry<Id>) -> String {
    format!("{}, {}", entry.name, chat_count_label(entry.chat_count))
}

/// A picture the grid is about to draw, with its stored content key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PictureRequest {
    pub(crate) target: PortraitId,
    pub(crate) key: String,
}

/// Opens the editor of a listed object, filled from its row.
pub(crate) type OpenFromRow = Rc<dyn Fn(&mut Library, &mut Window, &mut Context<Library>)>;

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
    Character(CharacterRequest),
    Persona(PersonaRequest),
    /// Delete this character or persona once the user confirms it. Answered by
    /// [`Library::card_deleted`].
    DeleteCard(PortraitId),
    SamplingPreset(PresetRequest),
    InstructPreset(GlobalPresetChange<InstructPreset>),
    ContextPreset(GlobalPresetChange<ContextPreset>),
    ReasoningPreset(GlobalPresetChange<ReasoningPreset>),
    SystemPrompt(SystemPromptRequest),
    RegexRule(RegexRequest),
    Macro(MacroRequest),
    Theme(ThemeRequest),
    ThemeDraft(ThemeDraftRequest),
    WorldBook(WorldBookRequest),
    /// The user is done with what brought them into the Library.
    Close,
    /// A window close that was held back for a draft may go ahead.
    CloseWindow,
    /// Settings that were held back for a draft may open.
    OpenSettings(Section),
    /// Import these dropped files into a new Import view, shown in place of the list.
    ImportFiles(Vec<PathBuf>),
    /// Ask for files with the platform's dialog and import them as this kind, or as the kind
    /// each one's keys say when there is none.
    ChooseImportFiles(Option<ImportKind>),
    /// Render a turn prompt preview and hand it to its pane.
    TurnPromptPreview(PreviewWanted),
}

/// What the user asked of the stored characters.
pub(crate) enum CharacterRequest {
    /// Read the stored card and open the editor on it. Answered by
    /// [`Library::open_character_editor`], or by a toast when the card cannot be read.
    Edit(CharacterId),
    /// Read the stored card and its picture and open the editor on an unsaved copy. Answered by
    /// [`Library::open_duplicate_editor`], or by a toast when the card cannot be read.
    Duplicate(CharacterId),
    /// Store the editor's draft, as a new character when it has no id. Answered by
    /// [`Library::role_saved`], or, when it is not stored, by
    /// [`Library::role_name_refused`] or [`Library::draft_save_failed`].
    Save(EditorId, Box<CharacterSave>),
}

/// What the user asked of the stored personas.
pub(crate) enum PersonaRequest {
    /// Read the stored persona and its picture and open the editor on it, reached from the list.
    /// Answered by [`Library::open_persona_editor`], or by a toast when the persona cannot be
    /// read.
    Edit(PersonaId),
    /// Read the stored persona and its picture and open the editor on an unsaved copy. Answered
    /// by [`Library::open_persona_duplicate`], or by a toast when the persona cannot be read.
    Duplicate(PersonaId),
    /// Store the editor's draft, as a new persona when it has no id. Answered by
    /// [`Library::role_saved`], or, when it is not stored, by
    /// [`Library::role_name_refused`] or [`Library::draft_save_failed`].
    Save(EditorId, Box<PersonaSave>),
}

/// A change to the stored sampling presets that the user asked for.
#[derive(PartialEq)]
pub(crate) enum PresetRequest {
    /// Answered by [`Library::preset_saved`] or [`Library::draft_save_failed`].
    Save(EditorId, PresetDraft),
    /// Answered by [`Library::preset_renamed`] or [`Library::fail_rename`].
    Rename {
        id: Uuid,
        name: String,
    },
    Duplicate(Uuid),
    /// Delete the preset once the user confirms it.
    Delete(Uuid),
}

/// What the theme editor's draft asks of the window and the themes folder.
pub(crate) enum ThemeDraftRequest {
    /// Show this theme object on the window in place of the configured theme.
    Preview(serde_json::Map<String, serde_json::Value>),
    /// The editor closed: show the configured theme again.
    EndPreview,
    /// Store the draft. Answered by [`Library::theme_saved`] or, when it is not stored, by
    /// [`Library::draft_save_failed`].
    Save(EditorId, ThemeDraft),
}

/// A change to the stored regex rules that the user asked for. Answered by
/// [`Library::show_regex_rules`] or [`Library::regex_change_failed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RegexRequest {
    SetEnabled {
        id: Uuid,
        enabled: bool,
    },
    /// Store the editor's draft. Answered by [`Library::regex_rule_saved`] or, when it is not
    /// stored, by [`Library::draft_save_failed`].
    Save(EditorId, RegexDraft),
    Duplicate(Uuid),
    /// Move the rule to just before `followers`, the rules the list already shows after it, in
    /// their order. Names the rules because a place in the list no longer holds once a change
    /// asked for earlier is stored.
    Move {
        id: Uuid,
        followers: Vec<Uuid>,
    },
    /// Delete the rule once the user confirms it. `number` is its place in the order the rules
    /// run, counting from 1, and `name` its name, as the list shows them.
    Delete {
        id: Uuid,
        number: usize,
        name: String,
    },
}

/// A change to the stored World books that the user asked for.
#[derive(Clone, PartialEq)]
pub(crate) enum WorldBookRequest {
    /// Open the editor on the stored book. Answered by [`Library::open_world_book_editor`], or
    /// by a toast when the book cannot be read.
    Edit(Uuid),
    /// Answered by [`Library::world_book_saved`] or [`Library::draft_save_failed`].
    Save(EditorId, WorldBookDraft),
    /// Answered by [`Library::world_book_renamed`] or
    /// [`Library::fail_world_book_rename`].
    Rename {
        id: Uuid,
        name: String,
    },
    Duplicate(Uuid),
    /// Write the book to a file the user chooses, then toast its path.
    Export(Uuid),
    /// Attach the book to every chat, or stop. A failure is answered by
    /// [`Library::note_world_book_switch`].
    SetGlobal {
        id: Uuid,
        global: bool,
    },
    /// Delete the book once the user confirms it.
    Delete(Uuid),
}

struct PictureFailure {
    target: PortraitId,
    message: SharedString,
}

/// The Library's characters and personas, each entry under the [`PortraitId`] its card shows.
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

fn portrait_entries<Id: Into<PortraitId>>(
    entries: Vec<LibraryEntry<Id>>,
) -> Vec<LibraryEntry<PortraitId>> {
    entries
        .into_iter()
        .map(|entry| LibraryEntry {
            id: entry.id.into(),
            name: entry.name,
            chat_count: entry.chat_count,
            about: entry.about,
            first_message: entry.first_message,
            picture_key: entry.picture_key,
        })
        .collect()
}

pub struct Library {
    entries: Option<Result<PortraitEntries, String>>,
    kind: Kind,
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
    presets: PresetList,
    instruct: PresetShelf<InstructPreset>,
    context: PresetShelf<ContextPreset>,
    reasoning: PresetShelf<ReasoningPreset>,
    system_prompts: SystemPromptList,
    regex: RegexList,
    macros: MacroList,
    themes: ThemeList,
    /// The bytes of each theme file as the themes were last listed.
    theme_contents: Rc<HashMap<PathBuf, Arc<[u8]>>>,
    world_books: WorldBookList,
    /// The context menu of a card.
    card_menu: Entity<RowMenu>,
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
            library.presets.rows.close_orphaned_menu(window, cx);
            library.instruct.rows.close_orphaned_menu(window, cx);
            library.context.rows.close_orphaned_menu(window, cx);
            library.reasoning.rows.close_orphaned_menu(window, cx);
            library.system_prompts.rows.close_orphaned_menu(window, cx);
            library.regex.rows.close_orphaned_menu(window, cx);
            library.macros.rows.close_orphaned_menu(window, cx);
            library.themes.close_orphaned_menu(window, cx);
            library.world_books.rows.close_orphaned_menu(window, cx);
            library.preview_selected_preset(cx);
        });
        let detail_preview = cx.new(|_| TurnPromptPreviewPane::read_only());
        let detail_preview_wanted =
            cx.subscribe(&detail_preview, |_, _, wanted: &PreviewWanted, cx| {
                cx.emit(LibraryEvent::TurnPromptPreview(wanted.clone()));
            });
        Self {
            entries: None,
            kind,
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
            presets: PresetList::new(cx),
            instruct: PresetShelf::new(cx),
            context: PresetShelf::new(cx),
            reasoning: PresetShelf::new(cx),
            system_prompts: SystemPromptList::new(cx),
            regex: RegexList::new(cx),
            macros: MacroList::new(cx),
            themes: ThemeList::new(cx),
            theme_contents: Rc::default(),
            world_books: WorldBookList::new(cx),
            card_menu: cx.new(|_| RowMenu::default()),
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

    /// Shows the stored objects, or why they could not be read.
    pub(crate) fn load(&mut self, entries: anyhow::Result<LibraryEntries>, cx: &mut Context<Self>) {
        self.entries = Some(
            entries
                .map(PortraitEntries::of)
                .map_err(|error| format!("{error:#}")),
        );
        // The presets do not wait for these, so a selection among them is left alone.
        match self.kind.cards() {
            Some(_) => self.refilter(cx),
            None => cx.notify(),
        }
    }

    /// The section the Library shows, which an editor open in it belongs to.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Whether the stored objects, or the reason they cannot be read, have arrived.
    pub fn is_loaded(&self) -> bool {
        self.entries.is_some()
    }

    /// Why the characters and personas could not be read, when they could not.
    pub fn cards_error(&self) -> Option<&str> {
        self.entries.as_ref()?.as_ref().err().map(String::as_str)
    }

    /// The accessible labels of the cards the grid lists, in order.
    pub fn card_labels(&self) -> Vec<String> {
        self.grid.labels(self.all_cards())
    }

    /// The filter field's name, which is also its placeholder.
    pub fn filter_label(&self) -> &'static str {
        self.kind.filter_label()
    }

    /// How many objects of `kind` are stored, once they have been read.
    fn stored_count(&self, kind: Kind) -> Option<usize> {
        let entries = || self.entries.as_ref()?.as_ref().ok();
        match kind {
            Kind::Character => Some(entries()?.characters.len()),
            Kind::Persona => Some(entries()?.personas.len()),
            Kind::SamplingPreset => self.presets.rows.count(),
            Kind::InstructPreset => self.instruct.rows.count(),
            Kind::ContextPreset => self.context.rows.count(),
            Kind::ReasoningPreset => self.reasoning.rows.count(),
            Kind::SystemPrompt => self.system_prompts.rows.count(),
            Kind::RegexRule => self.regex.rows.count(),
            Kind::Macro => self.macros.rows.count(),
            Kind::Theme => self.themes.count(),
            Kind::WorldBook => self.world_books.rows.count(),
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
        target: PortraitId,
        picture: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        self.grid.replace_picture(target, picture);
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

    fn selected_target(&self) -> Option<PortraitId> {
        self.kind.cards().and(self.selected_portrait().cloned())
    }

    /// Makes a new object of the kind on show, as the New button and its key ask.
    fn new_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            Kind::Character => self.new_character(window, cx),
            Kind::Persona => self.new_persona(window, cx),
            Kind::WorldBook => self.new_world_book(window, cx),
            Kind::SamplingPreset => self.new_preset(window, cx),
            Kind::InstructPreset => self.new_global_preset::<InstructPreset>(window, cx),
            Kind::ContextPreset => self.new_global_preset::<ContextPreset>(window, cx),
            Kind::ReasoningPreset => self.new_global_preset::<ReasoningPreset>(window, cx),
            Kind::SystemPrompt => self.new_system_prompt(window, cx),
            Kind::RegexRule => self.new_regex_rule(window, cx),
            Kind::Macro => self.new_macro(Arrival::List, window, cx),
            Kind::Theme => self.new_theme(window, cx),
        }
    }

    /// Whether New and Duplicate answer their keys from anywhere in the Library: not over an
    /// editor or the Import view, and not for Themes, whose list answers them itself.
    fn answers_item_keys(&self) -> bool {
        !self.holds_editor_or_import() && self.kind != Kind::Theme
    }

    /// Duplicates the object at the cursor of the list on show.
    fn duplicate_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            Kind::Character | Kind::Persona => self.duplicate_card_at_cursor(cx),
            Kind::WorldBook => {
                if let Some(id) = self.selected_world_book() {
                    self.duplicate_world_book(id, cx);
                }
            }
            Kind::SamplingPreset => {
                if let Some(id) = self.selected_preset() {
                    self.duplicate_preset(id, cx);
                }
            }
            Kind::InstructPreset => self.duplicate_selected_global_preset::<InstructPreset>(cx),
            Kind::ContextPreset => self.duplicate_selected_global_preset::<ContextPreset>(cx),
            Kind::ReasoningPreset => self.duplicate_selected_global_preset::<ReasoningPreset>(cx),
            Kind::SystemPrompt => {
                if let Some(entry) = self.system_prompts.rows.selected() {
                    self.duplicate_system_prompt(entry.prompt.id, window, cx);
                }
            }
            Kind::RegexRule => {
                if let Some(id) = self.selected_regex_rule() {
                    self.duplicate_regex_rule(id, cx);
                }
            }
            Kind::Macro => self.duplicate_selected_macro(window, cx),
            Kind::Theme => {}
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
        match self.kind {
            Kind::SamplingPreset => return self.filter_presets(query, cx),
            Kind::InstructPreset => {
                return self.filter_global_presets::<InstructPreset>(query, cx);
            }
            Kind::ContextPreset => {
                return self.filter_global_presets::<ContextPreset>(query, cx);
            }
            Kind::ReasoningPreset => {
                return self.filter_global_presets::<ReasoningPreset>(query, cx);
            }
            Kind::SystemPrompt => return self.filter_system_prompts(query, cx),
            Kind::RegexRule => return self.filter_regex_rules(query, cx),
            Kind::Macro => return self.filter_macros(query, cx),
            Kind::Theme => return self.filter_themes(query, cx),
            Kind::WorldBook => return self.filter_world_books(query, cx),
            Kind::Character | Kind::Persona => {}
        }
        self.set_cursor(None, cx);
        let kept = matching_positions(self.all_cards(), &query);
        self.grid.list(kept);
        self.set_cursor((!self.grid.is_empty()).then_some(0), cx);
        cx.notify();
    }

    pub(crate) fn switch_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_kind(kind);
        if self.kind == kind {
            return;
        }
        // The cursor points into the old kind's entries, so it goes before the kind does.
        self.set_cursor(None, cx);
        self.settle_lists(cx);
        self.kind = kind;
        self.filter.update(cx, |filter, cx| {
            filter.set_value("", window, cx);
            filter.set_placeholder(kind.filter_label(), window, cx);
        });
        self.refilter(cx);
    }

    /// Ends whatever was in progress on a row of any list.
    fn settle_lists(&mut self, cx: &mut Context<Self>) {
        self.presets.settle(cx);
        self.instruct.settle(cx);
        self.context.settle(cx);
        self.reasoning.settle(cx);
        self.system_prompts.rows.close_menu(cx);
        self.regex.settle(cx);
        self.macros.rows.close_menu(cx);
        self.themes.close_menu(cx);
        self.world_books.settle(cx);
        self.close_card_menu(cx);
    }

    fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An open editor has taken the filter off screen, except for the one of its own.
        match self.world_book_editor() {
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
        if self.stored_count(self.kind) == Some(0) {
            return &self.focus;
        }
        match self.kind {
            Kind::Character | Kind::Persona => self.grid.focus(),
            Kind::WorldBook => &self.world_books.rows.focus,
            Kind::SamplingPreset => &self.presets.rows.focus,
            Kind::InstructPreset => &self.instruct.rows.focus,
            Kind::ContextPreset => &self.context.rows.focus,
            Kind::ReasoningPreset => &self.reasoning.rows.focus,
            Kind::SystemPrompt => &self.system_prompts.rows.focus,
            Kind::RegexRule => self.regex.focus(),
            Kind::Macro => &self.macros.rows.focus,
            Kind::Theme => &self.themes.focus,
        }
    }

    /// Leaves the narrow layout's full-width details view and focuses what the kind's entries
    /// are shown in, or the Library itself when the kind has none.
    pub(crate) fn close_detail_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail_view = false;
        window.focus(self.items_focus(), cx);
        cx.notify();
    }

    /// Keeps the focused control on screen when the window's width changes the layout.
    fn adapt_layout(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if layout == Layout::Narrow {
            if self.detail_focus.contains_focused(window, cx) {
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
        if self.stored_count(self.kind) == Some(0) {
            return self.empty_kind(cx).into_any_element();
        }
        v_flex()
            .flex_1()
            .min_h_0()
            // Lines the cards or rows up with the toolbar, outside the space their focus ring
            // reserves.
            .m(-GRID_RING)
            .when(self.kind.cards().is_some(), |items| {
                items.on_action(cx.listener(|library, _: &EditItem, _, cx| {
                    library.edit_card_at_cursor(cx);
                }))
            })
            .when(self.kind.cards().is_some(), |items| {
                items.on_action(cx.listener(|library, _: &DeleteItem, _, cx| {
                    library.delete_card_at_cursor(cx);
                }))
            })
            .map(|items| match self.kind {
                Kind::Character | Kind::Persona => items.children(self.kind.cards().map(|cards| {
                    render_card_grid(self, cards, width + GRID_RING * 2., layout, cx)
                })),
                Kind::WorldBook => items.child(self.world_book_list(width, layout, cx)),
                Kind::SamplingPreset => items.child(self.preset_list(width, layout, cx)),
                Kind::InstructPreset => {
                    items.child(self.global_preset_list::<InstructPreset>(width, layout, cx))
                }
                Kind::ContextPreset => {
                    items.child(self.global_preset_list::<ContextPreset>(width, layout, cx))
                }
                Kind::ReasoningPreset => {
                    items.child(self.global_preset_list::<ReasoningPreset>(width, layout, cx))
                }
                Kind::SystemPrompt => items.child(self.system_prompt_rows(width, layout, cx)),
                Kind::RegexRule => items.child(self.regex_list(layout, cx)),
                Kind::Macro => items.child(self.macro_list(width, layout, cx)),
                Kind::Theme => items.child(self.theme_list(width, layout, cx)),
            })
            .into_any_element()
    }

    /// The detail panel in `layout`, empty without anything at the cursor.
    fn details(&self, layout: Layout, window: &Window, cx: &Context<Self>) -> Div {
        let parts = match self.kind {
            Kind::Character | Kind::Persona => self.card_detail(layout, window, cx),
            Kind::WorldBook => self.world_book_detail(layout, cx).map(Vec::from),
            Kind::SamplingPreset => self.preset_detail(layout, cx).map(Vec::from),
            Kind::InstructPreset => self
                .global_preset_detail::<InstructPreset>(layout, cx)
                .map(Vec::from),
            Kind::ContextPreset => self
                .global_preset_detail::<ContextPreset>(layout, cx)
                .map(Vec::from),
            Kind::ReasoningPreset => self
                .global_preset_detail::<ReasoningPreset>(layout, cx)
                .map(Vec::from),
            Kind::SystemPrompt => self.system_prompt_detail(layout, window, cx),
            Kind::RegexRule => self.regex_detail(layout, cx).map(Vec::from),
            Kind::Macro => self.macro_detail(layout, window, cx).map(Vec::from),
            Kind::Theme => self.theme_detail(layout, cx).map(Vec::from),
        };
        let panel = detail_panel::column(DETAIL_WIDTH, cx)
            .track_focus(&self.detail_focus)
            .rounded_br(inner_corner(cx));
        match parts {
            Some(parts) => panel
                .debug_selector(|| DETAIL_SELECTOR.to_owned())
                .children(parts),
            None => panel,
        }
    }
}

impl CardGridHost for Library {
    type Id = PortraitId;

    const SOURCE: &'static str = "the Library";

    fn card_grid(&self) -> &CardGrid {
        &self.grid
    }

    fn card_grid_mut(&mut self) -> &mut CardGrid {
        &mut self.grid
    }

    fn stored_cards(&self) -> Option<Result<&[LibraryEntry<PortraitId>], &str>> {
        Some(match self.entries.as_ref()? {
            Ok(entries) => Ok(match self.kind {
                Kind::Character => entries.characters.as_slice(),
                Kind::Persona => entries.personas.as_slice(),
                Kind::WorldBook
                | Kind::SamplingPreset
                | Kind::InstructPreset
                | Kind::ContextPreset
                | Kind::ReasoningPreset
                | Kind::SystemPrompt
                | Kind::RegexRule
                | Kind::Macro
                | Kind::Theme => &[],
            }),
            Err(error) => Err(error.as_str()),
        })
    }

    fn card_element_selector(&self, kind: CardKind, id: &PortraitId) -> String {
        card_selector(kind.kind(), id.uuid())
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
                if library.answers_item_keys() {
                    library.new_item(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|library, _: &DuplicateItem, window, cx| {
                if library.answers_item_keys() {
                    library.duplicate_item(window, cx);
                } else {
                    cx.propagate();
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
            .child(self.presets.rows.row_menu.clone())
            .child(self.instruct.rows.row_menu.clone())
            .child(self.context.rows.row_menu.clone())
            .child(self.reasoning.rows.row_menu.clone())
            .child(self.system_prompts.rows.row_menu.clone())
            .child(self.regex.rows.row_menu.clone())
            .child(self.macros.rows.row_menu.clone())
            .child(self.themes.row_menu.clone())
            .child(self.world_books.rows.row_menu.clone())
            .child(self.card_menu.clone())
            .child(content)
            .children(overlay)
    }
}
