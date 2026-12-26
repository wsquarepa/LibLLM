//! The Library: the modal that browses authored objects, with a rail of kinds, a filterable grid
//! of portrait cards or list of rows, a detail panel for what the cursor is on, and editors that
//! open in place.
//!
//! The view owns what it displays and reports what it needs as an event.
//! [`AppView`](crate::app_view::AppView) opens it in a dialog, does the work and hands the result
//! back. Pictures are asked for only for the cards the grid draws.

pub mod actions;
mod answers;
mod browser;
pub(crate) mod cards;
pub mod character_editor;
pub mod colour_field;
pub mod context_editor;
pub(crate) mod detail;
pub(crate) mod draft_identity;
pub mod editing;
pub mod editor;
pub(crate) mod grid;
pub mod importing;
pub mod instruct_editor;
pub mod item_details;
mod items;
pub mod macro_editor;
mod opening;
pub mod persona_editor;
pub(crate) mod preset_form;
mod rail;
pub mod reasoning_editor;
pub mod regex_editor;
pub mod regex_list;
pub(crate) mod request;
pub mod row_list;
pub mod sampling_editor;
pub mod system_prompt_editor;
pub mod theme_colours;
pub mod theme_editor;
pub(crate) mod theme_list;
pub mod toolbar;
mod toolkit_colour;
pub mod turn_prompt_preview;
pub(crate) mod world_book_draft;
pub mod world_book_editor;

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
    FocusHandle, Focusable, Image, Pixels, Render, Role, ScrollHandle, SharedString, Size,
    Subscription, Window, actions, div, prelude::*, px, size,
};
use gpui_component::button::Button;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use uuid::Uuid;

use self::actions::Act;
use self::browser::Browser;
use self::cards::CardSource;
use self::detail::DetailText;
use self::editing::{Arrival, BREADCRUMB_SELECTOR, Leave, OpenEditor};
use self::editor::EditorId;
use self::grid::{
    Activation, CardGrid, CardGridHost, Layout, RING as GRID_RING, matching_positions,
    picture_request, render_card_grid, request_pictures,
};
use self::importing::{HeldImport, OpenImport};
use self::regex_editor::RegexDraft;
use self::regex_list::RegexList;
use self::request::{ExportRequest, LibraryRequest};
use self::sampling_editor::PresetDraft;
use self::theme_editor::ThemeDraft;
use self::theme_list::ThemeRequest;
use self::turn_prompt_preview::{PreviewWanted, TurnPromptPreviewPane};
use self::world_book_editor::WorldBookEditor;
use crate::copy_feedback::Confirmation;
pub use crate::detail_panel::DETAIL_SCROLLED_SELECTOR;
use crate::detail_panel::{self, CopiedBlock};
use crate::dialog_controls::{
    DIALOG_BORDER, back_button, breadcrumb, close_button, dialog_size, header_bar, inner_corner,
    room, tab_stop_focus,
};
use crate::import_view::file_drop_layer;
use crate::keyboard::{LIBRARY_CONTEXT, LIBRARY_DETAIL_VIEW_CONTEXT};
use crate::portrait::PortraitId;
use crate::portrait_card;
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
pub const IMPORT_SELECTOR: &str = "library-import";
pub const FILTER_SELECTOR: &str = "library-filter";

/// The smallest the modal is drawn; it grows with the window and shrinks to fit a smaller one.
pub(crate) const DIALOG_MINIMUM_SIZE: Size<Pixels> = size(px(1000.), px(640.));
/// A Library narrower than this has no room for the detail panel beside its list.
const NARROW_BELOW: Pixels = px(820.);

impl Layout {
    /// How the Library, and with it the picker of a new session, lays out what it shows in
    /// `window`.
    pub(crate) fn of(window: &Window, cx: &App) -> Self {
        if dialog_size(DIALOG_MINIMUM_SIZE, window, cx).width < NARROW_BELOW {
            Self::Narrow
        } else {
            Self::Wide
        }
    }
}

const PADDING: Pixels = px(16.);
const GAP: Pixels = px(12.);
const HEADER_GAP: Pixels = px(8.);
const DETAIL_WIDTH: Pixels = px(300.);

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

    /// What an empty list of the kind says: what its items do, where the name does not tell,
    /// else that there are none.
    fn empty_label(self) -> String {
        match self {
            Self::WorldBook => "Facts added to the prompt when their keywords come up.".to_owned(),
            Self::RegexRule => "Find and replace in messages, prompts and exports.".to_owned(),
            Self::Macro => "Saved messages you send with /macro and a name.".to_owned(),
            Self::Character
            | Self::Persona
            | Self::SystemPrompt
            | Self::SamplingPreset
            | Self::InstructPreset
            | Self::ContextPreset
            | Self::ReasoningPreset
            | Self::Theme => format!("No {}", self.plural()),
        }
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

pub(crate) fn card_label<Id>(entry: &LibraryEntry<Id>) -> String {
    format!("{}, {}", entry.name, usage_label(entry.chat_count as usize))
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

impl LibraryEvent {
    /// Whether this and `other` ask for the same draft to be stored.
    fn stores_same_draft(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Change(request), Self::Change(other)) => request == other,
            (
                Self::ThemeDraft(ThemeDraftRequest::Save(_, draft)),
                Self::ThemeDraft(ThemeDraftRequest::Save(_, other)),
            ) => draft == other,
            _ => false,
        }
    }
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
    /// The layout last drawn.
    layout: Layout,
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

/// `part` of the details shown as a view of their own, which answers Escape by closing them.
fn closing_detail<E: InteractiveElement>(part: E, cx: &Context<Library>) -> E {
    part.key_context(LIBRARY_DETAIL_VIEW_CONTEXT)
        .on_action(cx.listener(|library, _: &CloseDetail, window, cx| {
            library.close_detail_view(window, cx);
        }))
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
            layout: Layout::Wide,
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
        self.detail_text = DetailText::of(self.described(), cx);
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
        // The list that would forget the last move is not drawn while nothing matches.
        self.forget_rule_move(cx);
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
        self.layout = layout;
        // Back is in the header, outside the panel, and belongs to the details all the same.
        let in_details =
            self.detail_focus.contains_focused(window, cx) || self.back_focus.is_focused(window);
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

    fn header(&self, title: impl IntoElement, cx: &Context<Self>) -> Div {
        let close =
            close_button(CLOSE_SELECTOR, cx).on_click(cx.listener(|library, _, window, cx| {
                if library.editor.is_some() {
                    library.request_leave(Leave::CloseLibrary, window, cx);
                } else if library.import.is_some() {
                    library.leave_import(Leave::CloseLibrary, window, cx);
                } else {
                    window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
                }
            }));
        header_bar(title, close, cx)
    }

    /// The header over a view inside a section: the open editor, the import or a narrow window's
    /// details, with an optional way back.
    fn breadcrumb_header(
        &self,
        back: Option<Button>,
        leading: &[&str],
        name: SharedString,
        cx: &Context<Self>,
    ) -> Div {
        let title = h_flex()
            .gap(HEADER_GAP)
            .children(back.map(|back| back.flex_shrink_0()))
            .child(breadcrumb(BREADCRUMB_SELECTOR, leading, name, cx).flex_1());
        self.header(title, cx)
    }

    /// The header over the details shown as a view of their own, whose Escape it answers too.
    fn detail_header(&self, cx: &Context<Self>) -> Div {
        let back = back_button(BACK_SELECTOR)
            .track_focus(&self.back_focus)
            .on_click(cx.listener(|library, _, window, cx| {
                library.close_detail_view(window, cx);
            }));
        let name = self.browser.kind.label().into();
        closing_detail(
            self.breadcrumb_header(Some(back), &["Library"], name, cx),
            cx,
        )
    }

    /// The rail, the filtered cards or rows, and the details of the one at the cursor.
    fn browser(&self, layout: Layout, window: &Window, cx: &Context<Self>) -> AnyElement {
        let corner = inner_corner(cx);
        if layout == Layout::Narrow && self.detail_view {
            return closing_detail(div().id("library-detail-view"), cx)
                .size_full()
                .child(
                    self.details(window, cx)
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
        let width = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).width;
        let items_width =
            (width - DIALOG_BORDER * 2. - rail::WIDTH - PADDING * 2. - detail_width).max(px(0.));
        h_flex()
            .size_full()
            .items_start()
            .child(self.rail(corner, window, cx))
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
                body.child(self.details(window, cx))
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
                    | Kind::ReasoningPreset => Act::Rename,
                    Kind::Character
                    | Kind::Persona
                    | Kind::RegexRule
                    | Kind::SystemPrompt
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

    /// The detail panel, empty without anything at the cursor.
    fn details(&self, window: &Window, cx: &Context<Self>) -> Div {
        let panel = detail_panel::column(DETAIL_WIDTH, cx)
            .track_focus(&self.detail_focus)
            .rounded_br(inner_corner(cx));
        let kind = self.browser.kind;
        let described = match kind.cards() {
            Some(cards) => self.selected().map(|entry| {
                let selector = object_selector(kind, entry.id.uuid());
                (selector, self.card_details(cards, entry, window, cx))
            }),
            None => self.browser.selected().map(|item| {
                let mut contents = vec![detail_panel::heading(item.name()).into_any_element()];
                contents.extend(self.item_details(item, window, cx));
                (item.selector(kind), contents)
            }),
        };
        let Some((selector, contents)) = described else {
            return panel;
        };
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

    fn card_min_width(&self) -> Pixels {
        portrait_card::SNUG_WIDTH
    }

    fn set_card_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        self.set_cursor(cursor, cx);
    }

    /// Selects the card. The narrow layout shows its details, and opening it in the wide one,
    /// where they are on screen already, edits it.
    fn open_card(
        &mut self,
        position: usize,
        activation: Activation,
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
            Layout::Wide => {
                window.focus(self.grid.focus(), cx);
                if activation == Activation::Open {
                    self.edit_selected(window, cx);
                }
            }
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
        let layout = Layout::of(window, cx);
        self.adapt_layout(layout, window, cx);
        // The details can show a card that the grid does not draw.
        let selected = self.selected().and_then(picture_request);
        request_pictures(self, selected.into_iter().collect(), cx);

        let overlay = self.drop_overlay(window, cx);
        let (header, body) = match (&self.editor, &self.import) {
            (Some(editor), _) => (self.editor_header(editor, cx), self.editor_body(editor, cx)),
            (None, Some(import)) => (
                self.import_header(import, cx),
                room().child(import.view.clone()),
            ),
            (None, None) if layout == Layout::Narrow && self.detail_view => (
                self.detail_header(cx),
                room().child(self.browser(layout, window, cx)),
            ),
            (None, None) => (
                self.header(
                    div()
                        .text_size(HEADING_SIZE)
                        .font_semibold()
                        .child("Library"),
                    cx,
                ),
                room().child(self.browser(layout, window, cx)),
            ),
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
            .size_full()
            .child(file_drop_layer({
                let library = cx.weak_entity();
                move |window, cx| {
                    library
                        .update(cx, |library, cx| library.files_dropped(window, cx))
                        .ok();
                }
            }))
            .child(self.browser.menu.clone())
            .child(header)
            .child(body)
            .children(overlay)
    }
}
