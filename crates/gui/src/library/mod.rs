//! The Library: the modal that browses authored objects, with a rail of kinds, a filterable grid
//! of portrait cards or list of rows, a detail panel, and editors that open in place.
//!
//! The view owns what it displays and reports what it needs as an event.
//! [`AppView`](crate::app_view::AppView) opens it in a dialog, does the work and hands the result
//! back. Pictures are asked for only for the cards the grid draws.

mod detail;
mod editing;
mod grid;
mod preset_detail;
mod preset_list;
mod sampling_editor;

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{LibraryEntries, LibraryEntry};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Image, Pixels, Render,
    Role, SharedString, Subscription, Window, actions, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _, VirtualListScrollHandle, h_flex,
    v_flex, window_paddings,
};
use uuid::Uuid;

use self::detail::DetailText;
use self::editing::OpenEditor;
pub use self::editing::{BREADCRUMB_SELECTOR, EDITOR_BACK_SELECTOR};
pub(crate) use self::editing::{EditorStart, Leave};
pub use self::preset_detail::{
    PRESET_DELETE_SELECTOR, PRESET_DUPLICATE_SELECTOR, PRESET_EDIT_SELECTOR,
};
use self::preset_list::PresetList;
pub use self::preset_list::{PRESET_RENAME_ERROR_SELECTOR, preset_row_selector};
pub(crate) use self::sampling_editor::PresetDraft;
pub use self::sampling_editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_SELECTOR, EDITOR_RESET_SELECTOR,
    EDITOR_SAVE_SELECTOR, EDITOR_SELECTOR, SamplingEditor, parameter_selector, slider_selector,
};
use crate::keyboard::{
    CursorDirection, LIBRARY_CONTEXT, LIBRARY_DETAIL_VIEW_CONTEXT, LIBRARY_RAIL_CONTEXT, NextItem,
    PreviousItem, cursor_index,
};
use crate::settings_modal::Section;
use crate::theme;

pub const LIBRARY_SELECTOR: &str = "library";
pub const CLOSE_SELECTOR: &str = "library-close";
pub const DETAIL_SELECTOR: &str = "library-detail";
pub const BACK_SELECTOR: &str = "library-back";
pub const CHANGE_PICTURE_SELECTOR: &str = "library-change-picture";
pub const PICTURE_ERROR_SELECTOR: &str = "library-picture-error";
pub const EMPTY_SELECTOR: &str = "library-empty";
pub const FIRST_MESSAGE_SELECTOR: &str = "library-first-message";
pub const NEW_SELECTOR: &str = "library-new";

/// The modal's preferred width; the dialog shrinks it to fit the window.
pub(crate) const DIALOG_WIDTH: Pixels = px(1100.);
const DIALOG_MAX_HEIGHT: Pixels = px(640.);
/// The dialog surface's border, on each side.
const DIALOG_BORDER: Pixels = px(1.);
/// A modal narrower than this shows the detail panel as a view of its own.
const NARROW_BELOW: Pixels = px(820.);
const PADDING: Pixels = px(16.);
const GAP: Pixels = px(12.);
const RAIL_WIDTH: Pixels = px(132.);
const DETAIL_WIDTH: Pixels = px(260.);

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
        RenameItem,
        DeleteItem,
        ShowItemMenu,
        SaveDraft
    ]
);

/// A kind of object the Library can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Character,
    Persona,
    SamplingPreset,
}

/// A kind shown as a grid of portrait cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CardKind {
    Character,
    Persona,
}

/// The rail's groups and their kinds, top to bottom.
const RAIL: [(&str, &[Kind]); 2] = [
    ("Chat content", &[Kind::Character, Kind::Persona]),
    ("Generation", &[Kind::SamplingPreset]),
];

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Character => "Characters",
            Self::Persona => "Personas",
            Self::SamplingPreset => "Sampling presets",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::Persona => "persona",
            Self::SamplingPreset => "sampling-preset",
        }
    }

    fn cards(self) -> Option<CardKind> {
        match self {
            Self::Character => Some(CardKind::Character),
            Self::Persona => Some(CardKind::Persona),
            Self::SamplingPreset => None,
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

    fn empty_label(self) -> &'static str {
        match self {
            Self::Character => "No characters",
            Self::Persona => "No personas",
        }
    }
}

/// Names an object's grid card so headless tests can find it.
pub fn card_selector(kind: Kind, slug: &str) -> String {
    format!("library-{}-{slug}", kind.key())
}

/// Names a kind's rail entry so headless tests can find it.
pub fn rail_selector(kind: Kind) -> String {
    format!("library-rail-{}", kind.key())
}

fn chat_count_label(count: u32) -> String {
    match count {
        1 => "In 1 chat".to_owned(),
        count => format!("In {count} chats"),
    }
}

fn card_label(entry: &LibraryEntry) -> String {
    format!("{}, {}", entry.name, chat_count_label(entry.chat_count))
}

/// The object a picture belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PictureTarget {
    pub(crate) kind: CardKind,
    pub(crate) slug: String,
}

/// A picture the grid is about to draw, with its stored content key.
#[derive(Clone, Debug)]
pub(crate) struct PictureRequest {
    pub(crate) target: PictureTarget,
    pub(crate) key: String,
}

pub(crate) enum LibraryEvent {
    LoadPictures(Vec<PictureRequest>),
    /// Ask the user for a new picture of this object and store it. Answered by
    /// [`Library::show_changed_picture`], [`Library::fail_picture_change`] or
    /// [`Library::cancel_picture_change`].
    ChangePicture(PictureTarget),
    SamplingPreset(PresetRequest),
    /// The user is done with what brought them into the Library.
    Close,
    /// A window close that was held back for a draft may go ahead.
    CloseWindow {
        quit: bool,
    },
    /// Settings that were held back for a draft may open.
    OpenSettings(Section),
}

/// A change to the stored sampling presets that the user asked for.
pub(crate) enum PresetRequest {
    /// Answered by [`Library::preset_saved`] or [`Library::preset_save_failed`].
    Save(PresetDraft),
    /// Answered by [`Library::finish_rename`] or [`Library::fail_rename`].
    Rename {
        id: Uuid,
        name: String,
    },
    Duplicate(Uuid),
    /// Delete the preset once the user confirms it.
    Delete(Uuid),
}

struct PictureFailure {
    target: PictureTarget,
    message: SharedString,
}

pub struct Library {
    entries: Option<Result<LibraryEntries, String>>,
    kind: Kind,
    filter: Entity<InputState>,
    /// Positions in the kind's entries of those the filter keeps.
    filtered: Vec<usize>,
    /// The selected card's position in `filtered`.
    cursor: Option<usize>,
    detail_text: DetailText,
    /// Whether the narrow layout shows the details instead of the grid.
    detail_view: bool,
    /// An entry is present once its picture was asked for, and holds it once it arrived.
    pictures: HashMap<PictureTarget, Option<Arc<Image>>>,
    changing_picture: bool,
    picture_failure: Option<PictureFailure>,
    focus: FocusHandle,
    rail_focus: FocusHandle,
    grid_focus: FocusHandle,
    detail_focus: FocusHandle,
    back_focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    presets: PresetList,
    editor: Option<OpenEditor>,
    _filter_subscription: Subscription,
}

impl EventEmitter<LibraryEvent> for Library {}

impl Focusable for Library {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Library {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name"));
        let filter_subscription = cx.subscribe(&filter, |library, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                library.refilter(cx);
            }
        });
        Self {
            entries: None,
            kind: Kind::Character,
            filter,
            filtered: Vec::new(),
            cursor: None,
            detail_text: DetailText::default(),
            detail_view: false,
            pictures: HashMap::new(),
            changing_picture: false,
            picture_failure: None,
            focus: cx.focus_handle(),
            // GPUI reads the Tab order from a tracked handle, not from the element.
            rail_focus: cx.focus_handle().tab_stop(true),
            grid_focus: cx.focus_handle(),
            detail_focus: cx.focus_handle(),
            back_focus: cx.focus_handle().tab_stop(true),
            scroll: VirtualListScrollHandle::new(),
            presets: PresetList::new(cx),
            editor: None,
            _filter_subscription: filter_subscription,
        }
    }

    pub(crate) fn filter_focus(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    /// Shows the stored objects, or why they could not be read.
    pub(crate) fn load(&mut self, entries: Result<LibraryEntries, String>, cx: &mut Context<Self>) {
        self.entries = Some(entries);
        // The presets do not wait for these, so a selection among them is left alone.
        match self.kind.cards() {
            Some(_) => self.refilter(cx),
            None => cx.notify(),
        }
    }

    /// Whether the stored objects, or the reason they cannot be read, have arrived.
    pub fn is_loaded(&self) -> bool {
        self.entries.is_some()
    }

    /// The accessible labels of the cards the grid lists, in order.
    pub fn card_labels(&self) -> Vec<String> {
        (0..self.filtered.len())
            .filter_map(|position| self.entry(position))
            .map(card_label)
            .collect()
    }

    pub fn selected_slug(&self) -> Option<&str> {
        self.selected().map(|entry| entry.slug.as_str())
    }

    /// The picture shown for the object, once it has arrived.
    pub fn picture(&self, kind: Kind, slug: &str) -> Option<&Arc<Image>> {
        self.card_picture(kind.cards()?, slug)
    }

    fn card_picture(&self, kind: CardKind, slug: &str) -> Option<&Arc<Image>> {
        self.pictures
            .get(&PictureTarget {
                kind,
                slug: slug.to_owned(),
            })?
            .as_ref()
    }

    /// Why the last picture change of the selected object failed.
    pub fn picture_error(&self) -> Option<&str> {
        let selected = self.selected_target()?;
        self.picture_failure
            .as_ref()
            .filter(|failure| failure.target == selected)
            .map(|failure| failure.message.as_ref())
    }

    /// Records a picture read for a [`LibraryEvent::LoadPictures`] request. A picture that
    /// arrived in the meantime, from a change, is newer and is kept.
    pub(crate) fn show_loaded_picture(
        &mut self,
        target: PictureTarget,
        picture: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.pictures.entry(target).or_default();
        if shown.is_none() {
            *shown = picture;
            cx.notify();
        }
    }

    pub(crate) fn show_changed_picture(
        &mut self,
        target: PictureTarget,
        picture: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        self.pictures.insert(target, picture);
        self.changing_picture = false;
        cx.notify();
    }

    pub(crate) fn fail_picture_change(
        &mut self,
        target: PictureTarget,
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

    fn entries(&self) -> &[LibraryEntry] {
        match &self.entries {
            Some(Ok(entries)) => match self.kind {
                Kind::Character => &entries.characters,
                Kind::Persona => &entries.personas,
                Kind::SamplingPreset => &[],
            },
            _ => &[],
        }
    }

    /// The entry of the card at `position` in the grid.
    fn entry(&self, position: usize) -> Option<&LibraryEntry> {
        self.entries().get(*self.filtered.get(position)?)
    }

    fn selected(&self) -> Option<&LibraryEntry> {
        self.entry(self.cursor?)
    }

    fn selected_target(&self) -> Option<PictureTarget> {
        let kind = self.kind.cards()?;
        self.selected().map(|entry| PictureTarget {
            kind,
            slug: entry.slug.clone(),
        })
    }

    fn browsing_presets(&self) -> bool {
        self.editor.is_none() && self.kind == Kind::SamplingPreset
    }

    /// Moves the cursor, or removes it. Leaving an object dismisses the failure it showed.
    fn set_cursor(&mut self, cursor: Option<usize>, cx: &mut Context<Self>) {
        let left = self.selected_target();
        self.cursor = cursor;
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

    fn refilter(&mut self, cx: &mut Context<Self>) {
        if self.kind == Kind::SamplingPreset {
            let query = self.filter.read(cx).value().to_string();
            self.filter_presets(query, cx);
            return;
        }
        self.set_cursor(None, cx);
        let query = self.filter.read(cx).value().to_lowercase();
        self.filtered = self
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        self.scroll.base_handle().set_offset(gpui::Point::default());
        cx.notify();
    }

    fn switch_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind == kind {
            return;
        }
        // The cursor points into the old kind's entries, so it goes before the kind does.
        self.set_cursor(None, cx);
        self.presets.settle();
        self.kind = kind;
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
        self.refilter(cx);
    }

    fn move_kind(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kinds: Vec<Kind> = RAIL
            .iter()
            .flat_map(|(_, kinds)| kinds.iter().copied())
            .collect();
        let current = kinds.iter().position(|kind| *kind == self.kind);
        if let Some(index) = cursor_index(current, kinds.len(), direction) {
            self.switch_kind(kinds[index], window, cx);
        }
    }

    fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An open editor has taken the filter off screen.
        if self.editor.is_some() {
            cx.propagate();
            return;
        }
        self.detail_view = false;
        window.focus(&self.filter_focus(cx), cx);
        cx.notify();
    }

    fn close_detail_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail_view = false;
        window.focus(&self.grid_focus, cx);
        cx.notify();
    }

    /// Keeps the focused control on screen when the window's width changes the layout.
    fn adapt_layout(&mut self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) {
        if narrow {
            if self.detail_focus.contains_focused(window, cx) {
                self.detail_view = true;
            }
        } else if std::mem::take(&mut self.detail_view) && self.back_focus.is_focused(window) {
            window.focus(&self.grid_focus, cx);
        }
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .justify_between()
            .child(div().text_lg().font_semibold().child("Library"))
            .child(self.close_button(cx))
    }

    fn close_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div().debug_selector(|| CLOSE_SELECTOR.to_owned()).child(
            Button::new("library-close")
                .small()
                .ghost()
                .icon(IconName::Close)
                .accessibility_label("Close")
                .on_click(cx.listener(|library, _, window, cx| {
                    if library.editor.is_some() {
                        library.request_leave(Leave::CloseLibrary, window, cx);
                    } else {
                        window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
                    }
                })),
        )
    }

    /// The rail, the filtered cards or rows, and the details of the selected one.
    fn browser(
        &self,
        width: Pixels,
        narrow: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        if narrow && self.detail_view {
            return div()
                .id("library-detail-view")
                .key_context(LIBRARY_DETAIL_VIEW_CONTEXT)
                .on_action(cx.listener(|library, _: &CloseDetail, window, cx| {
                    library.close_detail_view(window, cx);
                }))
                .size_full()
                .child(self.details(true, window, cx))
                .into_any_element();
        }
        let detail_width = if narrow { px(0.) } else { DETAIL_WIDTH + GAP };
        let items_width =
            (width - (DIALOG_BORDER + PADDING) * 2. - RAIL_WIDTH - GAP - detail_width).max(px(0.));
        let filter = div()
            .flex_1()
            .min_w_0()
            .child(Input::new(&self.filter).aria_label("Filter by name"));
        h_flex()
            .size_full()
            .items_start()
            .gap(GAP)
            .child(self.rail(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(GAP)
                    .child(
                        h_flex()
                            .gap(GAP)
                            .child(filter)
                            .when(self.kind == Kind::SamplingPreset, |bar| {
                                bar.child(self.new_button(cx))
                            }),
                    )
                    .map(|column| match self.kind.cards() {
                        Some(cards) => column.child(self.grid(cards, items_width, narrow, cx)),
                        None => column.child(self.preset_list(items_width, narrow, cx)),
                    }),
            )
            .when(!narrow, |body| {
                body.child(
                    div()
                        .w(DETAIL_WIDTH)
                        .h_full()
                        .flex_shrink_0()
                        .child(self.details(false, window, cx)),
                )
            })
            .into_any_element()
    }

    fn details(&self, own_view: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        match self.kind.cards() {
            Some(_) => self.detail(own_view, window, cx).into_any_element(),
            None => self.preset_detail(own_view, cx).into_any_element(),
        }
    }

    fn new_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div().debug_selector(|| NEW_SELECTOR.to_owned()).child(
            Button::new(NEW_SELECTOR)
                .outline()
                .label("New")
                .on_click(cx.listener(|library, _, window, cx| library.new_preset(window, cx))),
        )
    }

    fn rail(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .id("library-rail")
            .key_context(LIBRARY_RAIL_CONTEXT)
            .track_focus(&self.rail_focus)
            .role(Role::ListBox)
            .aria_label("Library kinds")
            .w(RAIL_WIDTH)
            .h_full()
            .flex_shrink_0()
            .gap_1()
            .map(|rail| theme::focus_ring(rail, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|library, _: &PreviousItem, window, cx| {
                library.move_kind(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, window, cx| {
                library.move_kind(CursorDirection::Next, window, cx);
            }))
            .children(RAIL.iter().map(|(group, kinds)| {
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(*group),
                    )
                    .children(kinds.iter().map(|kind| self.rail_entry(*kind, cx)))
            }))
    }

    fn rail_entry(&self, kind: Kind, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .id(kind.key())
            .debug_selector(move || rail_selector(kind))
            .role(Role::ListBoxOption)
            .aria_label(kind.label())
            .aria_selected(kind == self.kind)
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .when(kind == self.kind, |row| row.bg(cx.theme().accent))
            .hover(|row| row.bg(cx.theme().accent))
            .child(kind.label())
            .on_click(cx.listener(move |library, _, window, cx| {
                library.switch_kind(kind, window, cx);
                window.focus(&library.rail_focus, cx);
            }))
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The width and height the dialog gives its surface: the preferred size, less a margin
        // around it in a window too small for that.
        let viewport = window.viewport_size();
        let padding = window_paddings(window);
        let margins = cx.theme().spacing_tokens().lg * 2.;
        let width = DIALOG_WIDTH.min(viewport.width - padding.left - padding.right - margins);
        let height =
            DIALOG_MAX_HEIGHT.min(viewport.height - padding.top - padding.bottom - margins);
        let narrow = width < NARROW_BELOW;
        self.adapt_layout(narrow, window, cx);

        let content = match &self.editor {
            Some(editor) => self.editor_view(editor, cx).into_any_element(),
            None => v_flex()
                .size_full()
                .gap(GAP)
                .child(self.header(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.browser(width, narrow, window, cx)),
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
            .map(|library| self.on_preset_keys(library, cx))
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .p(PADDING)
            .child(content)
    }
}
