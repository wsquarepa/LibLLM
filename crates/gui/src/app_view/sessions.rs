//! The sessions the sidebar lists and the one the chat pane shows: opening, creating, renaming,
//! deleting and switching branches.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use adamantine_app::chat::Direction;
use adamantine_app::display::{DisplaySettings, shown_branch};
use adamantine_app::message_header::MessageAuthors;
use adamantine_app::sessions::likely_next_speaker;
use adamantine_app::sessions_store::{self, SessionStoreError, SessionSummary};
use adamantine_app::{branches, characters};
use adamantine_config::ConfigError;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{NodeId, Session};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{AppContext as _, Context, Task, Window};

use super::AppView;
use super::roles::StoredPicture;
use super::worker::{DATABASE_CLOSED, read_database, run_blocking};
use crate::chat_view::{ChatMessage, PendingWrite, ShownSession, visible_messages};
use crate::composer_chips::{CastMember, Chosen, ChosenGroup, ChosenRole};
use crate::new_chat::missing_default_persona;
use crate::portrait::PortraitId;

/// Reads the stored session `id` and renders its visible branch as the chat shows it. A card or
/// persona that exists but cannot be read leaves the messages' macros as stored and gives the
/// chat the reason to show above the composer, as do characters whose deletion cannot be read;
/// a send then fails with that reason.
fn load_open_session(
    db: &Database,
    id: String,
    display: &DisplaySettings,
) -> Result<OpenSession, SessionStoreError> {
    let session = sessions_store::open_session(db, &id)?;
    let (authors, mut role_problem) = match MessageAuthors::of(&session, db) {
        Ok(authors) => (authors, None),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error_chain(&error), "app_view.session_names");
            (
                MessageAuthors::default(),
                Some(format!(
                    "The names in this session could not be read: {}",
                    error_chain(&error)
                )),
            )
        }
    };
    let deleted = match characters::deleted_cast(&session, db) {
        Ok(cast) => cast.is_some(),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error_chain(&error), "app_view.session_deleted_cast");
            role_problem.get_or_insert_with(|| {
                format!(
                    "The characters of this session could not be read: {}",
                    error_chain(&error)
                )
            });
            false
        }
    };
    let shown = shown_branch(&session, &authors, display);
    let group = session.is_group().then(|| ChosenGroup {
        cast: chosen_cast(&id, &session, &authors),
        chat_mode: session.chat_mode,
        next_likely: likely_next_speaker(&session),
    });
    Ok(OpenSession {
        id,
        chosen: Chosen {
            character: ChosenRole {
                id: session.character().cloned(),
                name: authors.character_name().map(str::to_owned),
            },
            persona: ChosenRole {
                id: session.persona.clone(),
                name: authors.persona_name().map(str::to_owned),
            },
            group,
            deleted,
        },
        message_count: session.tree.node_count(),
        messages: visible_messages(&session, shown),
        authors,
        speaker_mode: session.is_group().then_some(session.chat_mode),
        new_round_speaks: likely_next_speaker(&session).is_some(),
        role_problem,
    })
}

/// The live members of the group `id` in cast order, each with the name `authors` holds for it.
/// A deleted member, which only a group stored before a deletion left every cast can hold, is
/// left out and logged.
fn chosen_cast(id: &str, session: &Session, authors: &MessageAuthors) -> Vec<CastMember> {
    let names = authors.cast_members();
    session
        .characters
        .iter()
        .filter(|member| {
            let deleted = authors.is_deleted_member(&member.id);
            if deleted {
                tracing::warn!(session_id = id, character_id = %member.id, "app_view.cast_member_deleted");
            }
            !deleted
        })
        .map(|member| CastMember {
            id: member.id.clone(),
            name: names
                .iter()
                .find(|(id, _)| **id == member.id)
                .map_or_else(String::new, |(_, name)| (*name).to_owned()),
            talkativeness: member.talkativeness,
        })
        .collect()
}

/// The session the chat pane shows.
pub(super) struct OpenSession {
    pub(super) id: String,
    pub(super) chosen: Chosen,
    message_count: usize,
    messages: Vec<ChatMessage>,
    authors: MessageAuthors,
    speaker_mode: Option<ChatMode>,
    new_round_speaks: bool,
    role_problem: Option<String>,
}

/// Which session the panes show once the sessions have been read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Opening {
    /// This one, or none when it is no longer listed.
    Session(String),
    /// None.
    Nothing,
    /// The remembered one if it is still listed, otherwise the most recent, otherwise none.
    Remembered(Option<String>),
    /// The most recent, or none.
    MostRecent,
}

impl Opening {
    /// The id of the listed session to open, if any. `sessions` is most recent first.
    fn choose(&self, sessions: &[SessionSummary]) -> Option<String> {
        let listed = |id: &String| sessions.iter().any(|summary| summary.id == *id);
        let most_recent = || sessions.first().map(|summary| summary.id.clone());
        match self {
            Self::Session(id) => Some(id.clone()).filter(listed),
            Self::Nothing => None,
            Self::Remembered(remembered) => remembered.clone().filter(listed).or_else(most_recent),
            Self::MostRecent => most_recent(),
        }
    }
}

/// The sessions as one read found them: the listing, the pictures its rows show by
/// character, and the session to open with the outcome of loading it. `open` is `None` when the
/// reading opens no session.
struct SessionsRead {
    sessions: Vec<SessionSummary>,
    pictures: Vec<StoredPicture<CharacterId>>,
    open: Option<Result<OpenSession, SessionStoreError>>,
}

/// Reads the sessions, the pictures of their characters and of the cast members their rows show,
/// as [`StoredPicture::read`] reads them for the keys in `live`, and the session `opening` asks for.
fn read_sessions(
    db: &Database,
    opening: &Opening,
    display: &DisplaySettings,
    live: &HashSet<String>,
) -> Result<SessionsRead, SessionStoreError> {
    let sessions = sessions_store::list_sessions(db, display)?;
    let mut read = HashSet::new();
    let pictures = sessions
        .iter()
        .flat_map(|session| {
            let solo = session
                .character_id
                .as_ref()
                .zip(session.character_picture_key.as_ref());
            let members = session
                .cast
                .iter()
                .flat_map(|cast| &cast.first)
                .filter_map(|member| Some((&member.id, member.picture_key.as_ref()?)));
            solo.into_iter().chain(members)
        })
        .filter(|(character, _)| read.insert(*character))
        .map(|(character, key)| {
            StoredPicture::read(
                db,
                &PortraitId::Character(character.clone()),
                key.clone(),
                character.clone(),
                live,
            )
        })
        .collect();
    let open = opening
        .choose(&sessions)
        .map(|id| load_open_session(db, id, display));
    Ok(SessionsRead {
        sessions,
        pictures,
        open,
    })
}

/// What the panes show when the sessions cannot be read again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailedListing {
    /// What they showed, which is still the open database's.
    KeepsShown,
    /// No session, because what they showed came from a database that was replaced.
    ShowsNone,
}

/// The reading of the sessions under way: what it opens, and the task that shows it. Replacing
/// it drops what it would still have shown, so an older listing never replaces a newer one.
pub(super) struct SessionsReading {
    opening: Opening,
    _task: Task<()>,
}

/// Why a new session was not created.
#[derive(Debug, thiserror::Error)]
enum CreateError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("{}", missing_default_persona(.persona))]
    DefaultPersonaMissing { persona: PersonaId },
    #[error(transparent)]
    Store(#[from] SessionStoreError),
}

/// Creates an empty session with the `default_persona` of the config saved at `config_path`. A
/// default persona that names no stored persona is [`CreateError::DefaultPersonaMissing`].
fn create_session_from_config(
    db: &mut Database,
    config_path: &Path,
) -> Result<String, CreateError> {
    let saved = adamantine_config::load_at(config_path)?;
    let default = saved.default_persona;
    sessions_store::create_session_with(db, default.as_ref()).map_err(|error| {
        match (error, default) {
            (SessionStoreError::PersonaNotFound { id }, Some(persona)) if persona == id => {
                CreateError::DefaultPersonaMissing { persona }
            }
            (other, _) => CreateError::Store(other),
        }
    })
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
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        self.path_write_started(cx);
        self.write_sessions(
            "switch_branch",
            move |db| branches::switch_branch(db, &id, node_id, direction),
            |view, _, cx| {
                view.path_write_ended(cx);
                view.refresh_open_session(cx);
            },
            |view, message, cx| {
                view.path_write_ended(cx);
                view.chat
                    .update(cx, |chat, cx| chat.show_error(message, cx));
            },
            cx,
        );
    }

    /// Holds sending in the chat while a write moves a stored Branch path, until the matching
    /// [`Self::path_write_ended`].
    pub(super) fn path_write_started(&mut self, cx: &mut Context<Self>) {
        self.chat.update(cx, |chat, cx| chat.path_write_started(cx));
    }

    pub(super) fn path_write_ended(&mut self, cx: &mut Context<Self>) {
        self.chat.update(cx, |chat, cx| chat.path_write_ended(cx));
    }

    /// Whether the sessions or the characters and personas shown with them are being read, or a
    /// change to the sessions is being stored.
    #[doc(hidden)]
    pub fn sessions_busy(&self) -> bool {
        self.sessions_reading.is_some() || self.roles_reading.is_some() || self.session_writes > 0
    }

    /// What the panes open once the sessions are read again without asking for another session:
    /// what the reading under way opens, otherwise the session open now.
    fn current_opening(&self) -> Opening {
        match (&self.sessions_reading, self.open_session_id()) {
            (Some(reading), _) => reading.opening.clone(),
            (None, Some(id)) => Opening::Session(id.to_owned()),
            (None, None) => Opening::Nothing,
        }
    }

    /// Reloads the open session after something was stored, so the panes show what is on
    /// record.
    pub(super) fn refresh_open_session(&mut self, cx: &mut Context<Self>) {
        let opening = self.current_opening();
        if opening != Opening::Nothing {
            self.show_sessions(opening, cx);
        }
    }

    /// Lists the sessions again, keeping the open one if it is still there.
    pub(super) fn relist_sessions(&mut self, cx: &mut Context<Self>) {
        self.read_and_show_sessions(self.current_opening(), FailedListing::KeepsShown, cx);
    }

    /// Lists the sessions of a database reopened after a loan and reopens the session that was
    /// open if it is still listed. A listing that cannot be read shows none of the sessions the
    /// panes held, which belonged to the database that was replaced.
    pub(super) fn relist_sessions_after_loan(&mut self, cx: &mut Context<Self>) {
        self.read_and_show_sessions(self.current_opening(), FailedListing::ShowsNone, cx);
    }

    /// Opens the session remembered in the settings if it still exists, otherwise the most
    /// recent one, otherwise none.
    pub(super) fn reopen_remembered_session(&mut self, cx: &mut Context<Self>) {
        let remembered = self.settings.last_session().map(str::to_owned);
        self.show_sessions(Opening::Remembered(remembered), cx);
    }

    /// Reads the sessions off the foreground, then lists them and opens what `opening` asks
    /// for. A reading that a later one overtakes is dropped.
    pub(super) fn show_sessions(&mut self, opening: Opening, cx: &mut Context<Self>) {
        self.read_and_show_sessions(opening, FailedListing::KeepsShown, cx);
    }

    fn read_and_show_sessions(
        &mut self,
        opening: Opening,
        on_failure: FailedListing,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            return;
        };
        let display = Arc::clone(&self.display);
        let read_opening = opening.clone();
        let live = self.portraits.live_keys();
        let reading = read_database(cx, location, move |db| {
            read_sessions(db, &read_opening, &display, &live)
        });
        let window = self.window;
        let task = cx.spawn(async move |this, cx| {
            let read = reading.await;
            cx.update_window(window, |_, window, cx| {
                this.update(cx, |view, cx| {
                    view.sessions_reading = None;
                    view.sessions_read(read, on_failure, window, cx);
                })
                .ok();
            })
            .ok();
        });
        self.sessions_reading = Some(SessionsReading {
            opening,
            _task: task,
        });
    }

    /// Makes the session the reading loaded the open one (or none), remembers it, and refreshes
    /// both panes. A listing that could not be read leaves the panes as `on_failure` says and
    /// says why.
    /// The focus a deleted row had, which the delete dialog gave back to it, moves to the
    /// sidebar once the row is gone.
    fn sessions_read(
        &mut self,
        read: anyhow::Result<SessionsRead>,
        on_failure: FailedListing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_for_draft = self.session_for_draft.take();
        let SessionsRead {
            sessions,
            pictures,
            open,
        } = match read {
            Ok(read) => read,
            Err(error) => {
                self.message_to_reveal = None;
                match on_failure {
                    FailedListing::KeepsShown => self
                        .chat
                        .update(cx, |chat, cx| chat.reload_failed(window, cx)),
                    FailedListing::ShowsNone => {
                        self.open = None;
                        self.show_in_sidebar(Vec::new(), Vec::new(), cx);
                        self.search_messages_again(cx);
                        self.chat.update(cx, |chat, cx| chat.show(None, window, cx));
                    }
                }
                self.report_read_failure("list", &error, cx);
                return;
            }
        };
        // Asked before the new listing drops the row and with it where it stood.
        let focus_after_delete = self
            .deleted_row
            .take_if(|deleted| !sessions.iter().any(|summary| summary.id == *deleted))
            .and_then(|deleted| {
                self.sidebar
                    .read(cx)
                    .focus_after_removing(&deleted, window, cx)
            });
        self.open = match open {
            Some(Ok(open)) => {
                self.settings.set_last_session(Some(&open.id));
                Some(open)
            }
            Some(Err(error)) => {
                self.report_read_failure("open", &error.into(), cx);
                None
            }
            None => {
                self.settings.set_last_session(None);
                None
            }
        };
        self.save_settings(cx);
        self.publish_sessions(sessions, pictures, window, cx);
        if let Some(focus) = focus_after_delete {
            window.focus(&focus, cx);
        }
        self.reveal_jumped_message(window, cx);
        if session_for_draft.is_some() && session_for_draft.as_deref() == self.open_session_id() {
            self.chat
                .update(cx, |chat, cx| chat.submit_composer(window, cx));
        }
    }

    fn report_read_failure(
        &mut self,
        operation: &'static str,
        error: &anyhow::Error,
        cx: &mut Context<Self>,
    ) {
        tracing::error!(operation, error = %error_chain(error.as_ref()), "app_view.sessions");
        self.fail_in_sidebar(format!("{error:#}"), cx);
    }

    /// Stores `write` off the foreground on a connection of its own, once every session write
    /// asked for before it is over, so the writes land in the order they were asked for. Every
    /// request the chat starts from now on waits for it too, so it reads what the user changed.
    /// Then hands `done` what `write` returned, or `failed` the message of why it failed, which is
    /// logged as `operation`. With no database open, `failed` hears so at once.
    pub(super) fn write_sessions<T: Send + 'static, E: Into<anyhow::Error> + 'static>(
        &mut self,
        operation: &'static str,
        write: impl FnOnce(&mut Database) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        failed: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((path, key)) = self.database_location() else {
            tracing::error!(operation, "app_view.sessions_without_database");
            failed(self, DATABASE_CLOSED.to_owned(), cx);
            return;
        };
        let (write_done, written) = PendingWrite::new();
        let previous = self.last_session_write.replace(written.clone());
        self.chat
            .update(cx, |chat, _| chat.wait_for_session_write(written));
        self.session_writes += 1;
        let writing = run_blocking(cx, move || -> anyhow::Result<T> {
            let _write_done = write_done;
            if let Some(previous) = previous {
                previous.wait();
            }
            let mut db = Database::open_current(&path, key.as_ref())?;
            write(&mut db).map_err(Into::into)
        });
        cx.spawn(async move |this, cx| {
            let written = writing.await;
            this.update(cx, |view, cx| {
                view.session_writes -= 1;
                match written {
                    Ok(written) => done(view, written, cx),
                    Err(error) => {
                        tracing::error!(operation, error = %error_chain(error.as_ref()), "app_view.sessions");
                        failed(view, format!("{error:#}"), cx);
                    }
                }
                view.report_writes_settled();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn fail_in_sidebar(&mut self, message: String, cx: &mut Context<Self>) {
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.fail(message, cx));
    }

    /// Opens a new, empty session with the `default_persona` of the saved config, both read and
    /// stored off the foreground. A default persona that names no stored persona refuses the
    /// chat and says why.
    pub(super) fn create_session(&mut self, cx: &mut Context<Self>) {
        let config_path = adamantine_config::config_path();
        self.write_sessions(
            "create",
            move |db| create_session_from_config(db, &config_path),
            |view, id, cx| view.show_sessions(Opening::Session(id), cx),
            Self::fail_in_sidebar,
            cx,
        );
    }

    /// Opens a new session as [`AppView::create_session`] does and sends the composer's draft in
    /// it. Does nothing while sessions are being read or stored, which may be about to open one.
    pub(super) fn create_session_for_draft(&mut self, cx: &mut Context<Self>) {
        if self.sessions_busy() {
            return;
        }
        let config_path = adamantine_config::config_path();
        self.write_sessions(
            "create",
            move |db| create_session_from_config(db, &config_path),
            |view, id, cx| {
                view.session_for_draft = Some(id.clone());
                view.show_sessions(Opening::Session(id), cx);
            },
            |view, message, cx| {
                view.chat
                    .update(cx, |chat, cx| chat.show_error(message, cx));
            },
            cx,
        );
    }

    pub(super) fn rename_session(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let (id, name) = (id.to_owned(), name.to_owned());
        self.write_sessions(
            "rename",
            move |db| sessions_store::rename_session(db, &id, &name),
            |view, (), cx| {
                view.sidebar
                    .update(cx, |sidebar, cx| sidebar.finish_rename(cx));
                view.relist_sessions(cx);
            },
            Self::fail_in_sidebar,
            cx,
        );
    }

    /// Deleting the open session opens the most recent one that remains.
    pub(super) fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.deleted_row = Some(id.clone());
        let deleted = id.clone();
        self.write_sessions(
            "delete",
            move |db| sessions_store::delete_session(db, &deleted),
            move |view, (), cx| {
                let opening = match view.current_opening() {
                    Opening::Session(open) if open == id => Opening::MostRecent,
                    opening => opening,
                };
                view.show_sessions(opening, cx);
            },
            Self::fail_in_sidebar,
            cx,
        );
    }

    fn publish_sessions(
        &mut self,
        sessions: Vec<SessionSummary>,
        pictures: Vec<StoredPicture<CharacterId>>,
        window: &mut Window,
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
                    authors: open.authors.clone(),
                    speaker_mode: open.speaker_mode,
                    new_round_speaks: open.new_round_speaks,
                    role_problem: open.role_problem.clone().map(Into::into),
                })
        });
        let listed: Vec<&str> = sessions.iter().map(|summary| summary.id.as_str()).collect();
        self.chat
            .update(cx, |chat, _| chat.forget_active_entries_except(&listed));
        self.show_in_sidebar(sessions, pictures, cx);
        self.search_messages_again(cx);
        self.chat
            .update(cx, |chat, cx| chat.show(shown, window, cx));
        self.publish_roles(cx);
        self.publish_sampling_chip(cx);
        self.publish_prompt_chip(cx);
        self.publish_world_book_chip(cx);
    }

    /// Lists `sessions` in the sidebar with their characters' `pictures`.
    fn show_in_sidebar(
        &mut self,
        sessions: Vec<SessionSummary>,
        pictures: Vec<StoredPicture<CharacterId>>,
        cx: &mut Context<Self>,
    ) {
        let open_id = self.open.as_ref().map(|open| open.id.clone());
        let pictures = self.cache_pictures(pictures);
        self.portraits.prune();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.show(sessions, open_id, pictures, cx)
        });
    }
}
