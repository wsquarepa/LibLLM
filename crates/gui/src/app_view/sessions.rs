//! The sessions the sidebar lists and the one the chat pane shows: opening, creating, renaming,
//! deleting and switching branches.

use adamantine_app::branches;
use adamantine_app::characters;
use adamantine_app::chat::Direction;
use adamantine_app::display::{DisplaySettings, shown_branch};
use adamantine_app::message_header::MessageAuthors;
use adamantine_app::prompt::RoleNames;
use adamantine_app::sessions_store::{self, SessionStoreError, SessionSummary};
use adamantine_core::config::Config;
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::Context;

use super::AppView;
use crate::chat_view::{ChatMessage, ShownSession, visible_messages};
use crate::composer_chips::Chosen;
use crate::new_chat::missing_default_persona;

/// Reads the stored session `id` and renders its visible branch as the chat shows it. A card or
/// persona that exists but cannot be read leaves the messages' macros as stored and gives the
/// chat the reason to show above the composer.
fn load_open_session(
    db: &Database,
    id: String,
    display: &DisplaySettings,
) -> Result<OpenSession, SessionStoreError> {
    let session = sessions_store::open_session(db, &id)?;
    let (names, names_error) = match RoleNames::of(&session, Some(db)) {
        Ok(names) => (names, None),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error_chain(&error), "app_view.session_names");
            (
                None,
                Some(format!(
                    "The names in this session could not be read: {}",
                    error_chain(&error)
                )),
            )
        }
    };
    let (authors, authors_error) = match MessageAuthors::of(&session, Some(db)) {
        Ok(authors) => (authors, None),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error_chain(&error), "app_view.message_authors");
            (
                MessageAuthors::default(),
                Some(format!(
                    "The names in this session could not be read: {}",
                    error_chain(&error)
                )),
            )
        }
    };
    let shown = shown_branch(&session, names.as_ref(), display);
    Ok(OpenSession {
        id,
        chosen: Chosen {
            character: session.character.clone(),
            persona: session.persona.clone(),
            group: session.is_group(),
        },
        message_count: session.tree.node_count(),
        messages: visible_messages(&session, shown),
        names,
        authors,
        role_problem: names_error.or(authors_error),
    })
}

/// The session the chat pane shows.
pub(super) struct OpenSession {
    pub(super) id: String,
    pub(super) chosen: Chosen,
    message_count: usize,
    messages: Vec<ChatMessage>,
    names: Option<RoleNames>,
    authors: MessageAuthors,
    role_problem: Option<String>,
}

impl AppView {
    /// Moves the open session to the sibling of `node_id` in `direction` and shows the branch
    /// that ends in, or says in the chat why it could not.
    pub(super) fn switch_branch(
        &mut self,
        node_id: NodeId,
        direction: Direction,
        cx: &mut Context<Self>,
    ) {
        let (Some(id), Some(db)) = (
            self.open_session_id().map(str::to_owned),
            self.session.open.as_mut().map(|open| &mut open.database),
        ) else {
            return;
        };
        match branches::switch_branch(db, &id, node_id, direction) {
            Ok(_) => self.refresh_open_session(cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.switch_branch");
                let message = error_chain(&error);
                self.chat
                    .update(cx, |chat, cx| chat.show_error(message, cx));
            }
        }
    }

    /// Reloads the open session after the chat stored something, so the panes show what is on
    /// record.
    pub(super) fn refresh_open_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        if let Some(sessions) = self.list_sessions(cx) {
            self.open_session(Some(id), sessions, cx);
        }
    }

    /// Opens the session remembered in the settings if it still exists, otherwise the most
    /// recent one, otherwise none.
    pub(super) fn reopen_remembered_session(&mut self, cx: &mut Context<Self>) {
        let Some(sessions) = self.list_sessions(cx) else {
            return;
        };
        let remembered = self
            .settings
            .last_session()
            .filter(|id| sessions.iter().any(|summary| summary.id == *id))
            .map(str::to_owned);
        let target = remembered.or_else(|| sessions.first().map(|summary| summary.id.clone()));
        if target.is_some() {
            self.open_session(target, sessions, cx);
        } else {
            self.publish_sessions(sessions, cx);
        }
    }

    pub(super) fn list_sessions(&mut self, cx: &mut Context<Self>) -> Option<Vec<SessionSummary>> {
        let db = self.database()?;
        match sessions_store::list_sessions(db, &self.display) {
            Ok(sessions) => Some(sessions),
            Err(error) => {
                self.report_session_error("list", &error, cx);
                None
            }
        }
    }

    fn report_session_error(
        &mut self,
        operation: &'static str,
        error: &SessionStoreError,
        cx: &mut Context<Self>,
    ) {
        tracing::error!(operation, error = %error_chain(&error), "app_view.sessions");
        let message = error_chain(error);
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.fail(message, cx));
    }

    /// The saved config a new chat starts from. One that cannot be read refuses the chat and
    /// says why.
    pub(super) fn new_chat_config(&mut self, cx: &mut Context<Self>) -> Option<Config> {
        match adamantine_config::load() {
            Ok(saved) => Some(saved),
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.new_chat_config");
                let message = error_chain(&error);
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(message, cx));
                None
            }
        }
    }

    /// Opens a new, empty session with the `default_persona` of the saved config. A default
    /// persona that names no stored persona refuses the chat and says why.
    pub(super) fn create_session(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.new_chat_config(cx) else {
            return;
        };
        let Some(db) = self.session.open.as_mut().map(|open| &mut open.database) else {
            return;
        };
        let persona = saved.default_persona.as_deref();
        match sessions_store::create_session_with(db, persona) {
            Ok(id) => {
                if let Some(sessions) = self.list_sessions(cx) {
                    self.open_session(Some(id), sessions, cx);
                }
            }
            Err(SessionStoreError::PersonaNotFound { slug }) if persona == Some(slug.as_str()) => {
                tracing::error!(persona = %slug, "app_view.default_persona_missing");
                let message = missing_default_persona(&slug);
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(message, cx));
            }
            Err(error) => self.report_session_error("create", &error, cx),
        }
    }

    pub(super) fn rename_session(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let Some(db) = self.database() else {
            return;
        };
        match sessions_store::rename_session(db, id, name) {
            Ok(()) => {
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.finish_rename(cx));
                if let Some(sessions) = self.list_sessions(cx) {
                    self.publish_sessions(sessions, cx);
                }
            }
            Err(error) => self.report_session_error("rename", &error, cx),
        }
    }

    /// Deleting the open session opens the most recent one that remains.
    pub(super) fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(db) = self.database() else {
            return;
        };
        if let Err(error) = sessions_store::delete_session(db, id) {
            self.report_session_error("delete", &error, cx);
            return;
        }
        let Some(sessions) = self.list_sessions(cx) else {
            return;
        };
        if self.open_session_id() == Some(id) {
            let next = sessions.first().map(|summary| summary.id.clone());
            self.open_session(next, sessions, cx);
        } else {
            self.publish_sessions(sessions, cx);
        }
    }

    /// Makes `id` the open session (or none), remembers it, and refreshes both panes.
    pub(super) fn open_session(
        &mut self,
        id: Option<String>,
        sessions: Vec<SessionSummary>,
        cx: &mut Context<Self>,
    ) {
        self.open = match (id, self.database()) {
            (Some(id), Some(db)) => match load_open_session(db, id, &self.display) {
                Ok(open) => {
                    self.settings.set_last_session(Some(&open.id));
                    Some(open)
                }
                Err(error) => {
                    self.report_session_error("open", &error, cx);
                    None
                }
            },
            (None, _) => {
                self.settings.set_last_session(None);
                None
            }
            (Some(_), None) => None,
        };
        self.settings.flush();
        self.publish_sessions(sessions, cx);
    }

    pub(super) fn publish_sessions(
        &mut self,
        sessions: Vec<SessionSummary>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.open.as_ref().and_then(|open| {
            sessions
                .iter()
                .find(|summary| summary.id == open.id)
                .map(|summary| ShownSession {
                    id: open.id.clone(),
                    name: summary.name.clone(),
                    message_count: open.message_count,
                    messages: open.messages.clone(),
                    names: open.names.clone(),
                    authors: open.authors.clone(),
                    role_problem: open.role_problem.clone().map(Into::into),
                })
        });
        self.show_in_sidebar(sessions, cx);
        self.chat.update(cx, |chat, cx| chat.show(shown, cx));
        self.publish_roles(cx);
        self.publish_sampling_chip(cx);
    }

    /// Lists `sessions` in the sidebar with their characters' current pictures.
    pub(super) fn show_in_sidebar(
        &mut self,
        sessions: Vec<SessionSummary>,
        cx: &mut Context<Self>,
    ) {
        let open_id = self.open.as_ref().map(|open| open.id.clone());
        self.portraits.prune();
        let database = self.session.open.as_ref().map(|open| &open.database);
        let pictures = sessions
            .iter()
            .filter_map(|session| {
                let db = database?;
                let slug = session.character_slug.as_deref()?;
                let key = session.character_picture_key.as_deref()?;
                let image = self
                    .portraits
                    .get_or_load(key, || characters::character_picture_for_key(db, slug, key))?;
                Some((session.id.clone(), image))
            })
            .collect();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.show(sessions, open_id, pictures, cx)
        });
    }
}
