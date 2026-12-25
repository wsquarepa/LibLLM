//! The sidebar: the stored sessions with their portrait, last message and its age, filtered by
//! name, and the controls to create, open, rename, export and delete them.
//!
//! The view owns what it displays and reports what the user asked for as a [`SidebarEvent`].
//! [`AppView`](crate::app_view::AppView) owns the database, does the work and then calls
//! [`Sidebar::show`] with the result. The window reuses the sidebar's last frame until the sidebar
//! is notified, so every change to what it draws has to notify. Only the ages change by themselves,
//! and `AppView` refreshes the whole window for them. Rows are plain elements, not a virtual list,
//! so a frame that does redraw the sidebar renders every row; switch to `gpui_component::list` if
//! that ever measures slow.

mod footer;
mod header;
pub mod message_hits;
mod row;

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::conversation_export::ExportFormat;
use adamantine_app::sessions_store::SessionSummary;
use adamantine_core::character::CharacterId;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Image,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window, div, px,
};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

use self::footer::UpdateOffer;
use self::message_hits::MessageSearch;
use crate::confirm;
use crate::feedback_line::{FeedbackLine, Tone, feedback_line, kept_line, summed_up_line};
use crate::keyboard::{CursorDirection, NextItem, PreviousItem, SIDEBAR_CONTEXT, cursor_step};
use crate::library::NewItem;
use crate::panes::{SIDEBAR_HEADING, SIDEBAR_SELECTOR};
use crate::row_menu::RowMenu;
use crate::theme::type_scale::SECONDARY_SIZE;

const SIDEBAR_PADDING: Pixels = px(16.);
const SECTION_GAP: Pixels = px(8.);
/// The space between two rows of the list, which a group's heading adds to up to [`SECTION_GAP`].
const SESSION_ROW_GAP: Pixels = px(2.);

const ERROR_SELECTOR: &str = "sidebar-error";
const UNSAVED_SETTING: &str = "Setting not saved";
pub const SEARCH_FIELD_SELECTOR: &str = "sidebar-search";
pub const SEARCH_TOOLTIP_SELECTOR: &str = "sidebar-search-tooltip";
/// The queries the search field's tooltip shows. A filter finds nothing without a word beside it.
pub const SEARCH_EXAMPLES: [&str; 5] = [
    "role:user redact",
    "before:2026-01-31 redact",
    "after:2026-01-01 redact",
    "session:Ada redact",
    "\"exact phrase\"",
];
pub const LIBRARY_BUTTON_SELECTOR: &str = "library-button";
pub const NEW_CHAT_SELECTOR: &str = "new-chat-button";
pub const SESSION_LIST_SELECTOR: &str = "session-list";
pub const CHATS_HEADING_SELECTOR: &str = "chats-heading";
pub const MESSAGES_HEADING_SELECTOR: &str = "messages-heading";
/// The muted line in place of the Messages group: the hint or why the query cannot be searched.
pub const MESSAGES_NOTE_SELECTOR: &str = "messages-note";
pub const NO_MATCHES_SELECTOR: &str = "no-matches";
/// The line in place of the Messages heading saying why the hit chosen did not open.
pub const UNOPENED_HIT_SELECTOR: &str = "unopened-hit";
pub const SETTINGS_BUTTON_SELECTOR: &str = "settings-button";
/// The spinner beside the gear while a long data operation runs.
pub const SETTINGS_SPINNER_SELECTOR: &str = "settings-spinner";
pub const UPDATE_BUTTON_SELECTOR: &str = "update-button";
pub const UPDATE_POPOVER_SELECTOR: &str = "update-popover";
pub const DISMISS_UPDATE_SELECTOR: &str = "dismiss-update";
pub const OPEN_RELEASE_PAGE_SELECTOR: &str = "open-release-page";
pub const RENAME_INPUT_SELECTOR: &str = "rename-input";
/// The line in place of a row's preview saying why the name typed is not taken.
pub const RENAME_ERROR_SELECTOR: &str = "rename-error";

/// Names a session row's root element so headless tests can find where it was laid out.
pub fn row_selector(id: &str) -> String {
    format!("session-row-{id}")
}

/// Names a session row's portrait so headless tests can find it.
pub fn portrait_selector(id: &str) -> String {
    format!("session-portrait-{id}")
}

/// Names the portrait of the cast member at `position` in a group's row so headless tests can
/// find it.
pub fn member_portrait_selector(id: &str, position: usize) -> String {
    format!("session-member-portrait-{id}-{position}")
}

/// Names the title in a session row so headless tests can find it.
pub fn title_selector(id: &str) -> String {
    format!("session-title-{id}")
}

/// Names the age in a session row so headless tests can find it.
pub fn age_selector(id: &str) -> String {
    format!("session-age-{id}")
}

/// Names the row of the message search hit at `index` so headless tests can find it.
pub fn hit_row_selector(index: usize) -> String {
    format!("message-hit-{index}")
}

/// Names the last message's line in a session row so headless tests can find it.
pub fn preview_selector(id: &str) -> String {
    format!("session-preview-{id}")
}

/// Whether a session named `name` is among those the search for `query` shows.
fn matches_search(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(&query.to_lowercase())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Open the start screen.
    NewChat,
    OpenLibrary,
    Open(String),
    Rename {
        id: String,
        name: String,
    },
    Delete(String),
    /// Export the session's Branch path in `format`.
    Export {
        id: String,
        format: ExportFormat,
    },
    OpenSettings,
    DismissUpdate(String),
    /// Search the stored messages for this trimmed query.
    SearchMessages(String),
    /// Open the session at the message of a search hit.
    OpenMessage {
        session_id: String,
        message_id: i64,
        /// Where the hit's first match starts in the stored text, as
        /// [`SearchHit::first_match_offset`](adamantine_storage::search::SearchHit::first_match_offset)
        /// gives it.
        first_match: Option<usize>,
    },
}

struct Renaming {
    id: String,
    input: Entity<InputState>,
    /// Whether Enter was pressed on what the field holds, which is no name.
    refused: bool,
    _typed: Subscription,
}

/// What the line below the session list says, and which part of the app said it.
struct Failure {
    report: SharedString,
    origin: Origin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// A request made here or in the window, such as a rename.
    Request,
    /// Settings, after it was closed.
    Settings,
    /// A write of a setting, after Settings was closed.
    UnsavedSetting,
}

pub struct Sidebar {
    sessions: Vec<SessionSummary>,
    pictures: HashMap<CharacterId, Arc<Image>>,
    open: Option<String>,
    renaming: Option<Renaming>,
    row_menu: Entity<RowMenu>,
    /// The session the row menu was last opened for.
    menu_row: Option<String>,
    error: Option<Failure>,
    search: Entity<InputState>,
    /// What the search field holds. A session shows when its name has it, ignoring case.
    query: String,
    messages: MessageSearch,
    focus_handle: FocusHandle,
    row_focus: HashMap<String, FocusHandle>,
    scroll: ScrollHandle,
    update: Option<UpdateOffer>,
    /// Whether a long data operation runs, which the gear shows with a spinner.
    working: bool,
    _search_changed: Subscription,
    _rows_changed: Subscription,
}

fn error_line(failure: &Failure) -> FeedbackLine {
    let report = failure.report.clone();
    match failure.origin {
        Origin::Request | Origin::Settings => {
            feedback_line(ERROR_SELECTOR, "Sessions", report, Tone::Failed)
        }
        // Short enough to show whole; the setting and the reason are under Details.
        Origin::UnsavedSetting => summed_up_line(
            ERROR_SELECTOR,
            UNSAVED_SETTING,
            UNSAVED_SETTING.into(),
            report,
            Tone::Failed,
        ),
    }
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let search_changed = cx.subscribe(&search, |sidebar, search, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let query = search.read(cx).value().to_string();
                sidebar.filter(query, cx);
            }
        });
        let rows_changed = cx.observe_in(&cx.entity(), window, |sidebar, _, window, cx| {
            sidebar.keep_focus_in_sight(window, cx);
        });
        Self {
            sessions: Vec::new(),
            pictures: HashMap::new(),
            open: None,
            renaming: None,
            row_menu: cx.new(|_| RowMenu::default()),
            menu_row: None,
            error: None,
            search,
            query: String::new(),
            messages: MessageSearch::new(),
            focus_handle: cx.focus_handle(),
            row_focus: HashMap::new(),
            scroll: ScrollHandle::new(),
            update: None,
            working: false,
            _search_changed: search_changed,
            _rows_changed: rows_changed,
        }
    }

    /// The focus of the search field, where the keyboard goes when it comes to the sidebar and
    /// no row of its own is to have it.
    pub(crate) fn search_focus(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }

    /// Where the keyboard goes once session `id` is deleted, if its row has it now: the row
    /// below, the row above for the last one, or the search field when no other row shows.
    /// `None` when the keyboard is elsewhere and stays there.
    pub(crate) fn focus_after_removing(
        &self,
        id: &str,
        window: &Window,
        cx: &App,
    ) -> Option<FocusHandle> {
        if !self.row_focus.get(id)?.is_focused(window) {
            return None;
        }
        let shown: Vec<&str> = self.shown_sessions().map(|s| s.id.as_str()).collect();
        let at = shown.iter().position(|shown| *shown == id)?;
        let beside = shown
            .get(at + 1)
            .or_else(|| at.checked_sub(1).and_then(|above| shown.get(above)));
        Some(beside.map_or_else(
            || self.search_focus(cx),
            |beside| self.row_focus[*beside].clone(),
        ))
    }

    /// Whether the keyboard is on the row of the open session.
    pub(crate) fn open_row_focused(&self, window: &Window) -> bool {
        self.open_id()
            .and_then(|id| self.row_focus.get(id))
            .is_some_and(|row| row.is_focused(window))
    }

    /// Puts the keyboard in the search field.
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    pub fn sessions(&self) -> &[SessionSummary] {
        &self.sessions
    }

    /// What the search field holds.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The sessions the search shows, in the order listed.
    pub fn shown_sessions(&self) -> impl Iterator<Item = &SessionSummary> {
        self.sessions
            .iter()
            .filter(|session| matches_search(&session.name, &self.query))
    }

    /// The heading of the Sessions group of the search results, or `None` when the query is
    /// empty or the group is, which leaves it out.
    pub fn chats_heading(&self) -> Option<String> {
        let count = self.shown_sessions().count();
        (!self.query.is_empty() && count > 0).then(|| format!("Sessions ({count})"))
    }

    /// Shows the sessions whose name has `query`. A rename of a row that goes out of sight is
    /// dropped.
    fn filter(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        let renamed_row_is_hidden = self.renaming.as_ref().is_some_and(|renaming| {
            !self
                .shown_sessions()
                .any(|session| session.id == renaming.id)
        });
        if renamed_row_is_hidden {
            self.renaming = None;
            self.error = None;
        }
        self.messages_follow_query(cx);
        self.scroll.set_offset(gpui::Point::default());
        cx.notify();
    }

    /// A rename can leave the focused row out of what the search shows, and a new listing can
    /// drop the row a menu is for. Either would leave the keyboard on something no longer
    /// drawn, so the menu closes and the search field takes the focus. Runs on every change of
    /// the sidebar, before the rows are drawn.
    fn keep_focus_in_sight(&self, window: &mut Window, cx: &mut Context<Self>) {
        let menu_row_is_gone = self
            .menu_session(cx)
            .is_some_and(|id| !self.shown_sessions().any(|session| session.id == id));
        if menu_row_is_gone {
            self.row_menu.update(cx, |menu, cx| menu.close(cx));
        }
        let focus_is_hidden = self.sessions.iter().any(|session| {
            !matches_search(&session.name, &self.query)
                && self.row_focus[&session.id].is_focused(window)
        });
        if menu_row_is_gone || focus_is_hidden {
            self.focus_search(window, cx);
        }
    }

    /// The portrait picture the row of this one-character session shows, if it has one.
    pub fn picture(&self, session_id: &str) -> Option<&Arc<Image>> {
        let summary = self
            .sessions
            .iter()
            .find(|summary| summary.id == session_id)?;
        self.character_picture(summary.character_id.as_ref()?)
    }

    /// The portrait picture the rows show for this character, if it has one.
    pub fn character_picture(&self, character: &CharacterId) -> Option<&Arc<Image>> {
        self.pictures.get(character)
    }

    pub fn open_id(&self) -> Option<&str> {
        self.open.as_deref()
    }

    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// The id of the session whose context menu is open.
    pub fn menu_session(&self, cx: &App) -> Option<&str> {
        self.menu_row
            .as_deref()
            .filter(|_| self.row_menu.read(cx).is_open())
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_ref().map(|failure| failure.report.as_ref())
    }

    /// Replaces the listed sessions and which one is open. A rename of a session that is no
    /// longer listed is dropped.
    pub fn show(
        &mut self,
        sessions: Vec<SessionSummary>,
        open: Option<String>,
        pictures: HashMap<CharacterId, Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        let mut previous_focus = std::mem::take(&mut self.row_focus);
        self.row_focus = sessions
            .iter()
            .map(|session| {
                let focus = previous_focus
                    .remove(&session.id)
                    .unwrap_or_else(|| cx.focus_handle());
                (session.id.clone(), focus)
            })
            .collect();
        self.pictures = pictures;
        self.sessions = sessions;
        self.open = open;
        let renamed_session_is_gone = self
            .renaming
            .as_ref()
            .is_some_and(|renaming| !self.sessions.iter().any(|s| s.id == renaming.id));
        if renamed_session_is_gone {
            self.renaming = None;
        }
        cx.notify();
    }

    /// Whether a session listed now is gone from `sessions` or has another name there, so that hits
    /// in it are out of date.
    pub(crate) fn lists_otherwise(&self, sessions: &[SessionSummary]) -> bool {
        let names: HashMap<&str, &str> = sessions
            .iter()
            .map(|session| (session.id.as_str(), session.name.as_str()))
            .collect();
        self.sessions
            .iter()
            .any(|listed| names.get(listed.id.as_str()) != Some(&listed.name.as_str()))
    }

    /// Shows why the last request failed.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_failure(message.into(), Origin::Request, cx);
    }

    /// Shows why something Settings did failed, once it has been closed.
    pub(crate) fn fail_from_settings(&mut self, message: String, cx: &mut Context<Self>) {
        self.show_failure(message.into(), Origin::Settings, cx);
    }

    /// Says that a setting was not saved, once Settings has been closed, with `report` naming
    /// the setting and the reason.
    pub(crate) fn fail_unsaved_setting(&mut self, report: String, cx: &mut Context<Self>) {
        self.show_failure(report.into(), Origin::UnsavedSetting, cx);
    }

    /// Drops what Settings had the line say. What a request said stays.
    pub(crate) fn clear_settings_error(&mut self, cx: &mut Context<Self>) {
        if self
            .error
            .take_if(|failure| failure.origin != Origin::Request)
            .is_some()
        {
            cx.notify();
        }
    }

    fn show_failure(&mut self, report: SharedString, origin: Origin, cx: &mut Context<Self>) {
        self.error = Some(Failure { report, origin });
        cx.notify();
    }

    /// Ends the rename of the session `id` to `name`, which was stored, and hands the keyboard from
    /// the field to the row. A name typed since stays as it is.
    pub(crate) fn finish_rename(
        &mut self,
        id: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(renaming) = self
            .renaming
            .take_if(|renaming| renaming.id == id && renaming.input.read(cx).value() == name)
        else {
            return;
        };
        self.error = None;
        if renaming.input.focus_handle(cx).is_focused(window) {
            window.focus(&self.row_focus[id], cx);
        }
        cx.notify();
    }

    /// The focus of every result the cursor runs through, sessions then message hits, each with
    /// its position among the list's children.
    fn cursor_stops(&self) -> Vec<(FocusHandle, usize)> {
        let first_session = self.first_session_child();
        let mut stops: Vec<_> = self
            .shown_sessions()
            .enumerate()
            .map(|(index, session)| (self.row_focus[&session.id].clone(), first_session + index))
            .collect();
        stops.extend(self.hit_stops(first_session + stops.len()));
        stops
    }

    /// Where the first session row is among the list's children, under the Sessions heading.
    fn first_session_child(&self) -> usize {
        usize::from(self.chats_heading().is_some())
    }

    fn move_selection(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming.is_some() {
            cx.propagate();
            return;
        }
        let stops = self.cursor_stops();
        let current = stops
            .iter()
            .position(|(focus, _)| focus.contains_focused(window, cx));
        let Some(index) = cursor_step(current, stops.len(), direction) else {
            if current == Some(0) && matches!(direction, CursorDirection::Previous) {
                self.focus_search(window, cx);
            } else {
                cx.propagate();
            }
            return;
        };
        let (focus, child) = &stops[index];
        window.focus(focus, cx);
        self.scroll.scroll_to_item(*child);
        cx.notify();
    }

    /// Moves the keyboard from the search field to the first result, if there is one.
    fn enter_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((focus, child)) = self.cursor_stops().into_iter().next() else {
            return;
        };
        window.focus(&focus, cx);
        self.scroll.scroll_to_item(child);
        cx.stop_propagation();
        cx.notify();
    }

    /// Esc ends a rename, and on a search result goes back to the search field.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_a_result = !self.query.is_empty()
            && self
                .cursor_stops()
                .iter()
                .any(|(focus, _)| focus.is_focused(window));
        if self.renaming.is_some() {
            self.cancel_rename(window, cx);
        } else if on_a_result {
            self.focus_search(window, cx);
        } else {
            cx.propagate();
        }
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.renaming = None;
        self.error = None;
        cx.emit(SidebarEvent::Open(id.to_owned()));
        cx.notify();
    }

    /// Replaces the row's name with an input holding it. Enter commits and Escape cancels.
    pub fn begin_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.id == id)
        {
            return;
        }
        let Some(name) = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.clone())
        else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |state, cx| {
            let all = 0..name.len();
            state.set_value(name, window, cx);
            state.set_selected_range(all, cx);
            state.focus(window, cx);
        });
        let typed = cx.subscribe(&input, |sidebar, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => sidebar.commit_rename(cx),
            InputEvent::Change => sidebar.refuse_name(false, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        });
        self.error = None;
        self.renaming = Some(Renaming {
            id: id.to_owned(),
            input,
            refused: false,
            _typed: typed,
        });
        cx.notify();
    }

    /// Asks for the name typed, which the field keeps, with the keyboard, until it is stored.
    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = &self.renaming else {
            return;
        };
        let name = renaming.input.read(cx).text().to_string();
        if name.trim().is_empty() {
            self.refuse_name(true, cx);
            return;
        }
        cx.emit(SidebarEvent::Rename {
            id: renaming.id.clone(),
            name,
        });
    }

    fn refuse_name(&mut self, refused: bool, cx: &mut Context<Self>) {
        if let Some(renaming) = &mut self.renaming {
            renaming.refused = refused;
            cx.notify();
        }
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(renaming) = self.renaming.take() {
            self.error = None;
            window.focus(&self.row_focus[&renaming.id], cx);
            cx.notify();
        }
    }

    /// Asks before deleting the session. Nothing is deleted until it is confirmed.
    pub fn request_delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(summary) = self.sessions.iter().find(|s| s.id == id) else {
            return;
        };
        let consequence = format!(
            "Delete the session \"{}\" and its messages? This cannot be undone.",
            summary.name
        );
        // The dialog gives the focus back to what has it now, which for a menu's Delete would
        // be the menu that is closing.
        window.focus(&self.row_focus[id], cx);
        let sidebar = cx.weak_entity();
        let id = id.to_owned();
        confirm::destructive(
            "Delete session",
            consequence,
            "Delete session",
            window,
            cx,
            move |_, cx| {
                // A sidebar that is gone has nothing left to delete from.
                sidebar
                    .update(cx, |_, cx| cx.emit(SidebarEvent::Delete(id.clone())))
                    .ok();
            },
        );
    }

    /// The session rows, followed by the message hits while searching.
    fn chat_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let heading = self.chats_heading().map(|heading| {
            div()
                .debug_selector(|| CHATS_HEADING_SELECTOR.to_owned())
                .flex_shrink_0()
                .pb(SECTION_GAP - SESSION_ROW_GAP)
                .text_size(SECONDARY_SIZE)
                .font_semibold()
                .text_color(muted)
                .child(heading)
                .into_any_element()
        });
        let rows: Vec<_> = self
            .shown_sessions()
            .map(|summary| self.render_row(summary, cx))
            .collect();
        let message_group = self.message_group(cx);
        v_flex()
            .id(SESSION_LIST_SELECTOR)
            .debug_selector(|| SESSION_LIST_SELECTOR.to_owned())
            .role(gpui::Role::List)
            .aria_label("Sessions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap(SESSION_ROW_GAP)
            .children(heading)
            .children(rows)
            .children(message_group)
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("sidebar-pane")
            .debug_selector(|| SIDEBAR_SELECTOR.to_owned())
            .role(gpui::Role::Navigation)
            .aria_label(SIDEBAR_HEADING)
            .key_context(SIDEBAR_CONTEXT)
            .size_full()
            .p(SIDEBAR_PADDING)
            .gap(SECTION_GAP)
            .on_action(cx.listener(|sidebar, _: &PreviousItem, window, cx| {
                sidebar.move_selection(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|sidebar, _: &NextItem, window, cx| {
                sidebar.move_selection(CursorDirection::Next, window, cx);
            }))
            .on_action(cx.listener(|_, _: &NewItem, _, cx| cx.emit(SidebarEvent::NewChat)))
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|sidebar, _: &Escape, window, cx| {
                sidebar.escape(window, cx);
            }))
            .child(self.row_menu.clone())
            .child(self.header(cx))
            .child(
                // The line kept for why a request failed is below the list, which gives it the
                // room, so the rows stay where they are.
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.chat_list(cx))
                    .child(kept_line(self.error.as_ref().map(error_line))),
            )
            .child(self.footer(cx))
    }
}
