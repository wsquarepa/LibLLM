//! The sidebar: the stored sessions with their character and last activity, and the controls to
//! create, open, rename and delete them.
//!
//! The view owns what it displays and reports what the user asked for as a [`SidebarEvent`].
//! [`AppView`](crate::app_view::AppView) owns the database, does the work and then calls
//! [`Sidebar::show`] with the result. Rows are plain elements, not a virtual list, so a very long
//! session history renders every row; switch to `gpui_component::list` if that ever measures slow.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::CharacterEntry;
use adamantine_app::sessions_store::SessionSummary;
use adamantine_app::update_check::NewerRelease;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, Image, InteractiveElement as _, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, WindowExt as _, h_flex, v_flex};

use crate::keyboard::{
    ActivateItem, CursorDirection, DeleteSession, NextItem, PreviousItem, RenameSession,
    SESSION_ROW_CONTEXT, SIDEBAR_CONTEXT, cursor_index,
};

use crate::panes::{SIDEBAR_HEADING, SIDEBAR_SELECTOR, pane};
use crate::portrait::portrait;
use crate::theme;

pub const NEW_CHAT_SELECTOR: &str = "new-chat-button";
pub const NEW_CHAT_WITH_CHARACTER_SELECTOR: &str = "new-chat-with-character-button";
pub const SETTINGS_BUTTON_SELECTOR: &str = "settings-button";
pub const UPDATE_BUTTON_SELECTOR: &str = "update-button";
pub const UPDATE_POPOVER_SELECTOR: &str = "update-popover";
pub const DISMISS_UPDATE_SELECTOR: &str = "dismiss-update";
pub const OPEN_RELEASE_PAGE_SELECTOR: &str = "open-release-page";
pub const RENAME_INPUT_SELECTOR: &str = "rename-input";
pub const DELETE_DIALOG_SELECTOR: &str = "delete-dialog";

/// Names a session row's root element so headless tests can find where it was laid out.
pub fn row_selector(id: &str) -> String {
    format!("session-row-{id}")
}

/// Names a session row's portrait so headless tests can find it.
pub fn portrait_selector(id: &str) -> String {
    format!("session-portrait-{id}")
}

/// Names a character's entry in the new-chat menu so headless tests can click it.
pub fn new_chat_character_selector(slug: &str) -> String {
    format!("new-chat-character-{slug}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    NewChat,
    /// A new chat that starts from the character with this slug.
    NewChatWith(String),
    Open(String),
    Rename {
        id: String,
        name: String,
    },
    Delete(String),
    OpenSettings,
    DismissUpdate(String),
}

struct UpdateOffer {
    release: NewerRelease,
    running_version: String,
}

struct Renaming {
    id: String,
    input: Entity<InputState>,
    _commit_on_enter: Subscription,
}

pub struct Sidebar {
    sessions: Vec<SessionSummary>,
    pictures: HashMap<String, Arc<Image>>,
    characters: Vec<CharacterEntry>,
    open: Option<String>,
    renaming: Option<Renaming>,
    pending_delete: Option<SessionSummary>,
    error: Option<SharedString>,
    focus_handle: FocusHandle,
    /// Held so that closing Settings can return the focus to the button that opens it.
    settings_button_focus: FocusHandle,
    row_focus: HashMap<String, FocusHandle>,
    scroll: ScrollHandle,
    update: Option<UpdateOffer>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            sessions: Vec::new(),
            pictures: HashMap::new(),
            characters: Vec::new(),
            open: None,
            renaming: None,
            pending_delete: None,
            error: None,
            focus_handle: cx.focus_handle(),
            settings_button_focus: cx.focus_handle().tab_stop(true),
            row_focus: HashMap::new(),
            scroll: ScrollHandle::new(),
            update: None,
        }
    }

    /// The focus of the button that opens Settings.
    pub fn settings_button_focus(&self) -> &FocusHandle {
        &self.settings_button_focus
    }

    pub fn sessions(&self) -> &[SessionSummary] {
        &self.sessions
    }

    /// The portrait picture the row of this session shows, if it has one.
    pub fn picture(&self, session_id: &str) -> Option<&Arc<Image>> {
        self.pictures.get(session_id)
    }

    pub fn open_id(&self) -> Option<&str> {
        self.open.as_deref()
    }

    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// The session a delete confirmation is currently asking about.
    pub fn pending_delete(&self) -> Option<&SessionSummary> {
        self.pending_delete.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Replaces the listed sessions and which one is open. A rename of a session that is no
    /// longer listed is dropped.
    pub fn show(
        &mut self,
        sessions: Vec<SessionSummary>,
        open: Option<String>,
        pictures: HashMap<String, Arc<Image>>,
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

    /// Replaces the characters the new-chat menu offers.
    pub fn show_characters(&mut self, characters: Vec<CharacterEntry>, cx: &mut Context<Self>) {
        self.characters = characters;
        cx.notify();
    }

    pub fn characters(&self) -> &[CharacterEntry] {
        &self.characters
    }

    /// Shows why the last request failed.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Ends a rename the application accepted.
    pub fn finish_rename(&mut self, cx: &mut Context<Self>) {
        self.renaming = None;
        self.error = None;
        cx.notify();
    }

    fn move_selection(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sessions.is_empty() || self.renaming.is_some() {
            cx.propagate();
            return;
        }
        let current = self
            .sessions
            .iter()
            .position(|session| self.row_focus[&session.id].contains_focused(window, cx));
        let Some(index) = cursor_index(current, self.sessions.len(), direction) else {
            return;
        };
        window.focus(&self.row_focus[&self.sessions[index].id], cx);
        self.scroll.scroll_to_item(index);
        cx.notify();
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
            state.set_value(name, window, cx);
            state.focus(window, cx);
        });
        let commit_on_enter = cx.subscribe_in(
            &input,
            window,
            |sidebar, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    sidebar.commit_rename(window, cx);
                }
            },
        );
        self.error = None;
        self.renaming = Some(Renaming {
            id: id.to_owned(),
            input,
            _commit_on_enter: commit_on_enter,
        });
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = &self.renaming else {
            return;
        };
        let name = renaming.input.read(cx).text().to_string();
        window.focus(&self.row_focus[&renaming.id], cx);
        cx.emit(SidebarEvent::Rename {
            id: renaming.id.clone(),
            name,
        });
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            self.error = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    /// Opens a confirmation dialog naming the session. Nothing is deleted until it is confirmed.
    pub fn request_delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(summary) = self.sessions.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        let message = format!(
            "Delete \"{}\"? Its messages are removed for good.",
            summary.name
        );
        let this = cx.entity().downgrade();
        let id = summary.id.clone();
        self.pending_delete = Some(summary);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let confirmed = this.clone();
            let closed = this.clone();
            let id = id.clone();
            let closed_id = id.clone();
            alert
                .title("Delete session")
                .description(
                    div()
                        .debug_selector(|| DELETE_DIALOG_SELECTOR.to_owned())
                        .child(message.clone()),
                )
                .confirm()
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    confirmed
                        .update(cx, |_, cx| cx.emit(SidebarEvent::Delete(id.clone())))
                        .ok();
                    true
                })
                .on_close(move |_, window, cx| {
                    closed
                        .update(cx, |sidebar, cx| {
                            sidebar.pending_delete = None;
                            let id = closed_id.clone();
                            cx.defer_in(window, move |sidebar, window, cx| {
                                if !sidebar.sessions.iter().any(|session| session.id == id) {
                                    window.focus(&sidebar.focus_handle, cx);
                                }
                            });
                            cx.notify();
                        })
                        .ok();
                })
        });
        cx.notify();
    }

    fn render_row(&self, summary: &SessionSummary, cx: &mut Context<Self>) -> AnyElement {
        let id = summary.id.clone();
        let is_open = self.open.as_deref() == Some(id.as_str());
        let rename_input = self
            .renaming
            .as_ref()
            .filter(|renaming| renaming.id == id)
            .map(|renaming| renaming.input.clone());
        let details = match &summary.character {
            Some(character) => format!("{character} · {}", summary.age_label()),
            None => summary.age_label(),
        };
        let this = cx.entity().downgrade();
        let rename_target = id.clone();
        let delete_target = id.clone();
        let click_target = id.clone();
        let element_id: ElementId = SharedString::from(format!("session-{id}")).into();

        let heading = match &rename_input {
            Some(input) => div()
                .debug_selector(|| RENAME_INPUT_SELECTOR.to_owned())
                .child(Input::new(input).aria_label("Session name"))
                .into_any_element(),
            None => div()
                .font_medium()
                .truncate()
                .child(summary.name.clone())
                .into_any_element(),
        };

        let focus = &self.row_focus[&id];
        let activate_target = id.clone();
        let rename_key_target = id.clone();
        let delete_key_target = id.clone();
        div()
            .id(element_id)
            .role(gpui::Role::ListItem)
            .aria_label(summary.name.clone())
            .aria_selected(is_open)
            .when(rename_input.is_none(), |row| {
                row.key_context(SESSION_ROW_CONTEXT)
            })
            .track_focus(focus)
            .tab_stop(true)
            .on_action(cx.listener(move |sidebar, _: &ActivateItem, _, cx| {
                sidebar.select(&activate_target, cx);
            }))
            .on_action(cx.listener(move |sidebar, _: &RenameSession, window, cx| {
                sidebar.begin_rename(&rename_key_target, window, cx);
            }))
            .on_action(cx.listener(move |sidebar, _: &DeleteSession, window, cx| {
                sidebar.request_delete(&delete_key_target, window, cx);
            }))
            .debug_selector(|| row_selector(&id))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .when(is_open, |row| {
                row.bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground)
            })
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .when(rename_input.is_none(), |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |sidebar, event: &ClickEvent, window, cx| {
                        window.focus(&sidebar.row_focus[&click_target], cx);
                        if event.click_count() >= 2 {
                            sidebar.begin_rename(&click_target, window, cx);
                        } else {
                            sidebar.select(&click_target, cx);
                        }
                    }))
            })
            .when_some(summary.character.as_deref(), |row, name| {
                row.child(
                    portrait(name, self.pictures.get(&id).cloned(), px(24.))
                        .debug_selector(|| portrait_selector(&id)),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(heading)
                    .child(div().text_xs().truncate().child(details)),
            )
            .context_menu(move |menu, _, _| {
                let rename = {
                    let this = this.clone();
                    let id = rename_target.clone();
                    PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                        this.update(cx, |sidebar, cx| sidebar.begin_rename(&id, window, cx))
                            .ok();
                    })
                };
                let delete = {
                    let this = this.clone();
                    let id = delete_target.clone();
                    PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        this.update(cx, |sidebar, cx| sidebar.request_delete(&id, window, cx))
                            .ok();
                    })
                };
                menu.item(rename).item(delete)
            })
            .into_any_element()
    }
}

impl Sidebar {
    /// A button whose menu lists the imported characters; picking one starts a chat from its
    /// greeting. The menu is built when it opens, so it lists the characters shown at that time.
    fn render_new_chat_with_character(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let characters = self.characters.clone();
        div()
            .debug_selector(|| NEW_CHAT_WITH_CHARACTER_SELECTOR.to_owned())
            .w_full()
            .child(
                Button::new("new-chat-with-character")
                    .outline()
                    .w_full()
                    .label("New chat with character")
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        if characters.is_empty() {
                            return menu
                                .item(PopupMenuItem::new("No characters imported").disabled(true));
                        }
                        characters.iter().fold(menu, |menu, character| {
                            let this = this.clone();
                            let slug = character.slug.clone();
                            let unreadable = character.problem.is_some();
                            let name = if unreadable {
                                format!("{} (unreadable)", character.name)
                            } else {
                                character.name.clone()
                            };
                            let selector = new_chat_character_selector(&character.slug);
                            menu.item(
                                PopupMenuItem::element(move |_, _| {
                                    let selector = selector.clone();
                                    div().debug_selector(move || selector).child(name.clone())
                                })
                                .disabled(unreadable)
                                .on_click(move |_, _, cx| {
                                    if unreadable {
                                        return;
                                    }
                                    let slug = slug.clone();
                                    this.update(cx, |_, cx| {
                                        cx.emit(SidebarEvent::NewChatWith(slug))
                                    })
                                    .ok();
                                }),
                            )
                        })
                    }),
            )
    }
}

impl Sidebar {
    pub(crate) fn offer_update(
        &mut self,
        release: NewerRelease,
        running_version: String,
        cx: &mut Context<Self>,
    ) {
        self.update = Some(UpdateOffer {
            release,
            running_version,
        });
        cx.notify();
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w_full()
            .gap_2()
            .child(
                Button::new("open-settings")
                    .debug_selector(|| SETTINGS_BUTTON_SELECTOR.to_owned())
                    .track_focus(&self.settings_button_focus)
                    .flex_1()
                    .icon(IconName::Settings)
                    .label("Settings")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenSettings))),
            )
            .children(
                self.update
                    .as_ref()
                    .map(|update| self.update_popover(update, cx)),
            )
    }

    fn update_popover(&self, update: &UpdateOffer, cx: &mut Context<Self>) -> Popover {
        let summary = format!(
            "Adamantine Chat {} is available. You have {}.",
            update.release.version, update.running_version
        );
        let url = update.release.html_url.clone();
        let sidebar = cx.weak_entity();
        Popover::new(UPDATE_POPOVER_SELECTOR)
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new(UPDATE_BUTTON_SELECTOR)
                    .debug_selector(|| UPDATE_BUTTON_SELECTOR.to_owned())
                    .label("Update"),
            )
            .content(move |_, _, cx| {
                let url = url.clone();
                let sidebar = sidebar.clone();
                v_flex()
                    .debug_selector(|| UPDATE_POPOVER_SELECTOR.to_owned())
                    .max_w(px(320.))
                    .gap_3()
                    .child(div().child(summary.clone()))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new(DISMISS_UPDATE_SELECTOR)
                                    .debug_selector(|| DISMISS_UPDATE_SELECTOR.to_owned())
                                    .label("Dismiss")
                                    .on_click(cx.listener(move |state, _, window, cx| {
                                        state.dismiss(window, cx);
                                        sidebar.update(cx, Sidebar::dismiss_update).ok();
                                    })),
                            )
                            .child(
                                Button::new(OPEN_RELEASE_PAGE_SELECTOR)
                                    .debug_selector(|| OPEN_RELEASE_PAGE_SELECTOR.to_owned())
                                    .label("Open release page")
                                    .primary()
                                    .on_click(cx.listener(move |state, _, window, cx| {
                                        state.dismiss(window, cx);
                                        cx.open_url(&url);
                                    })),
                            ),
                    )
            })
    }

    fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        if let Some(offer) = self.update.take() {
            cx.emit(SidebarEvent::DismissUpdate(offer.release.version));
            cx.notify();
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .sessions
            .iter()
            .map(|summary| self.render_row(summary, cx))
            .collect();
        let list = v_flex()
            .id("session-list")
            .role(gpui::Role::List)
            .aria_label("Sessions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap_1()
            .p_1()
            .children(rows);
        pane(SIDEBAR_HEADING, SIDEBAR_SELECTOR)
            .id("sidebar-pane")
            .role(gpui::Role::Navigation)
            .aria_label(SIDEBAR_HEADING)
            .key_context(SIDEBAR_CONTEXT)
            .on_action(cx.listener(|sidebar, _: &PreviousItem, window, cx| {
                sidebar.move_selection(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|sidebar, _: &NextItem, window, cx| {
                sidebar.move_selection(CursorDirection::Next, window, cx);
            }))
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .track_focus(&self.focus_handle)
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|sidebar, _: &Escape, window, cx| {
                sidebar.cancel_rename(window, cx);
            }))
            .gap_2()
            .child(
                div()
                    .debug_selector(|| NEW_CHAT_SELECTOR.to_owned())
                    .w_full()
                    .child(
                        Button::new("new-chat")
                            .w_full()
                            .label("New chat")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewChat))),
                    ),
            )
            .child(self.render_new_chat_with_character(cx))
            .when_some(self.error.clone(), |pane, message| {
                pane.child(div().text_color(cx.theme().danger).child(message))
            })
            .when(self.sessions.is_empty(), |pane| {
                pane.child(div().text_sm().child("No chats yet").px(px(8.)))
            })
            .child(list)
            .child(self.footer(cx))
    }
}
