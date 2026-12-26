//! The sessions the sidebar lists and the one the chat pane shows: opening, creating, renaming,
//! deleting and switching branches.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use adamantine_app::chat::Direction;
use adamantine_app::display::{DisplaySettings, shown_branch};
use adamantine_app::message_header::MessageAuthors;
use adamantine_app::sessions::{NextSpeaker, next_speaker};
use adamantine_app::sessions_store::{self, SessionStoreError, SessionSummary};
use adamantine_app::{branches, characters};
use adamantine_config::ConfigError;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{App, Context, EntityId, Image, Window};
use uuid::Uuid;

use super::roles::{ReadPicture, read_pictures};
use super::work::{Asked, Read};
use super::{AppView, feedback};
use crate::chat_view::{ChatMessage, MESSAGE_NOT_SENT, Save, ShownSession, visible_messages};
use crate::confirm;
use crate::new_chat::MISSING_DEFAULT_PERSONA;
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
    Ok(OpenSession {
        id,
        character_deleted: deleted,
        next_speaker: next_speaker(&session),
        message_count: session.tree.node_count(),
        messages: visible_messages(&session, shown),
        authors,
        speaker_mode: session.is_group().then_some(session.chat_mode),
        role_problem,
    })
}

/// The session the chat pane shows.
pub(super) struct OpenSession {
    pub(super) id: String,
    pub(super) character_deleted: bool,
    next_speaker: NextSpeaker,
    message_count: usize,
    messages: Vec<ChatMessage>,
    authors: MessageAuthors,
    speaker_mode: Option<ChatMode>,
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
/// character, and the session to open with the outcome of loading it and the portraits of its
/// messages' authors. `open` is `None` when the reading opens no session.
struct SessionsRead {
    sessions: Vec<SessionSummary>,
    pictures: Vec<ReadPicture<CharacterId>>,
    open: Option<Result<OpenSession, SessionStoreError>>,
    portraits: Vec<ReadPicture<PortraitId>>,
}

/// Reads the sessions, the pictures of their characters and of the cast members their rows show,
/// and the session `opening` asks for with the portraits of its authors. The pictures are read as
/// [`ReadPicture::read`] reads them for the keys in `live`, those of the rows first.
fn read_sessions(
    db: &Database,
    opening: &Opening,
    display: &DisplaySettings,
    mut live: HashSet<String>,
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
                .flatten()
                .filter_map(|member| Some((&member.id, member.picture_key.as_ref()?)));
            solo.into_iter().chain(members)
        })
        .filter(|(character, _)| read.insert(*character))
        .map(|(character, key)| {
            ReadPicture::read(
                db,
                &PortraitId::Character(character.clone()),
                key.clone(),
                character.clone(),
                &mut live,
            )
        })
        .collect();
    let open = opening
        .choose(&sessions)
        .map(|id| load_open_session(db, id, display));
    let authors: Vec<PortraitId> = match &open {
        Some(Ok(open)) => open.authors.portraits().map(PortraitId::from).collect(),
        Some(Err(_)) | None => Vec::new(),
    };
    let portraits = read_pictures(db, authors.iter(), &mut live);
    Ok(SessionsRead {
        sessions,
        pictures,
        open,
        portraits,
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

/// A change to the stored sessions, with everything it stores.
#[derive(PartialEq)]
pub(super) enum SessionWrite {
    /// A session for the composer's draft.
    CreateForDraft,
    /// The chat this new-chat wizard asked for, which asks again only once it was told of a
    /// failure.
    CreateChat(EntityId),
    Fork {
        session: String,
        at: NodeId,
    },
    Rename {
        session: String,
        name: String,
    },
    Delete(String),
    Save(Save),
    SwitchBranch {
        session: String,
        at: NodeId,
        direction: Direction,
    },
    JumpTo {
        session: String,
        message: NodeId,
    },
    ReplaceDeletedCharacter {
        session: String,
        character: CharacterId,
    },
    SetSamplingPreset {
        session: String,
        preset: Uuid,
    },
    SetSystemPrompt {
        session: String,
        prompt: Uuid,
    },
    SetAuthorNote {
        session: String,
        note: AuthorNote,
    },
    AttachWorldBook {
        session: String,
        book: Uuid,
        attached: bool,
    },
}

/// Why a new session was not created.
#[derive(Debug, thiserror::Error)]
enum CreateError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("{MISSING_DEFAULT_PERSONA}")]
    DefaultPersonaMissing,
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
                CreateError::DefaultPersonaMissing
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
        let asked = SessionWrite::SwitchBranch {
            session: id.clone(),
            at: node_id,
            direction,
        };
        self.write_branch_path(
            "switch_branch",
            asked,
            move |db| branches::switch_branch(db, &id, node_id, direction),
            |view, _, _, cx| view.refresh_open_session(cx),
            |view, message, _, cx| {
                view.chat
                    .update(cx, |chat, cx| chat.show_error(message, cx));
            },
            cx,
        );
    }

    /// Stores what `save` holds, tells the chat what came of it, and shows its session with it.
    pub(super) fn save(&mut self, save: Save, cx: &mut Context<Self>) {
        let (stored, refused) = (save.clone(), save.clone());
        self.write_sessions(
            "save",
            SessionWrite::Save(save.clone()),
            move |db| save.store(db),
            move |view, (), _, cx| {
                view.chat
                    .update(cx, |chat, cx| chat.save_ended(&stored, Ok(()), cx));
                view.refresh_open_session(cx);
            },
            move |view, reason, _, cx| {
                view.chat
                    .update(cx, |chat, cx| chat.save_ended(&refused, Err(reason), cx));
            },
            cx,
        );
    }

    /// [`Self::write_sessions`] for a write that moves a stored Branch path. The chat asks for no
    /// reply until it shows the Branch that led to.
    pub(super) fn write_branch_path<T: Send + 'static, E: Into<anyhow::Error> + 'static>(
        &mut self,
        operation: &'static str,
        asked: SessionWrite,
        write: impl FnOnce(&mut Database) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        failed: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let asked = self.write_sessions(
            operation,
            asked,
            write,
            |view, written, window, cx| {
                view.chat.update(cx, |chat, cx| chat.path_write_ended(cx));
                done(view, written, window, cx);
                if view.sessions_opening.is_some() {
                    view.chat.update(cx, |chat, cx| chat.wait_for_branch(cx));
                }
            },
            |view, message, window, cx| {
                view.chat.update(cx, |chat, cx| chat.path_write_ended(cx));
                failed(view, message, window, cx);
            },
            cx,
        );
        if asked == Asked::Queued {
            self.chat.update(cx, |chat, cx| chat.path_write_started(cx));
        }
    }

    /// What the panes open once the sessions are read again without asking for another session:
    /// what the reading under way opens, otherwise the session open now.
    fn current_opening(&self) -> Opening {
        match (&self.sessions_opening, self.open_session_id()) {
            (Some(opening), _) => opening.clone(),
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

    /// Runs `leave`, which stores or opens another session, once nothing of the open one that is
    /// not stored would go with it: a write under way may be storing it, and the user is asked
    /// about the rest, an edit and then a reply. Cancel stores nothing and stays.
    pub(super) fn leave_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        leave: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) {
        match self.chat.read(cx).all_unsaved(cx).next() {
            None => leave(self, window, cx),
            Some(_) if self.work.is_writing() => self.after_writes(
                move |view, window, cx| view.leave_session(window, cx, leave),
                cx,
            ),
            Some(unsaved) => {
                let (this, title) = (cx.weak_entity(), unsaved.title());
                let consequence = "Leaving this session discards it.";
                let discard = move |window: &mut Window, cx: &mut App| {
                    this.update(cx, |view, cx| {
                        view.chat
                            .update(cx, |chat, cx| chat.discard(&unsaved, window, cx));
                        view.leave_session(window, cx, leave.clone());
                    })
                    .ok();
                };
                confirm::destructive(title, consequence, "Discard", window, cx, discard);
            }
        }
    }

    /// Opens the session remembered in the settings if it still exists, otherwise the most
    /// recent one, otherwise none.
    pub(super) fn reopen_remembered_session(&mut self, cx: &mut Context<Self>) {
        let remembered = self.settings.read(cx).window().last_session;
        self.show_sessions(Opening::Remembered(remembered), cx);
    }

    /// Reads the sessions off the foreground, then lists them and opens what `opening` asks
    /// for, or the session of a message being sent, which would otherwise be left empty. A reading
    /// that a later one overtakes is dropped.
    pub(super) fn show_sessions(&mut self, opening: Opening, cx: &mut Context<Self>) {
        self.read_and_show_sessions(opening, FailedListing::KeepsShown, cx);
    }

    fn read_and_show_sessions(
        &mut self,
        opening: Opening,
        on_failure: FailedListing,
        cx: &mut Context<Self>,
    ) {
        if self.session.open.is_none() {
            return;
        }
        let opening = self
            .session_for_draft
            .clone()
            .map_or(opening, Opening::Session);
        let display = Arc::clone(&self.display);
        self.sessions_opening = Some(opening.clone());
        self.publish_opening(cx);
        self.read_with_pictures(
            Read::Sessions,
            move |db, live| read_sessions(db, &opening, &display, live),
            move |view, read, window, cx| {
                view.sessions_opening = None;
                view.publish_opening(cx);
                view.sessions_read(read, on_failure, window, cx);
                view.close_after_first_send(window, cx);
            },
            cx,
        );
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
            portraits,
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
                        self.show_in_sidebar(Vec::new(), HashMap::new(), cx);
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
        let left = self.open_session_id().map(str::to_owned);
        self.open = match open {
            Some(Ok(open)) => {
                let id = Some(open.id.clone());
                self.edit_window(|window| window.last_session = id, cx);
                Some(open)
            }
            Some(Err(error)) => {
                self.report_read_failure("open", &error.into(), cx);
                None
            }
            None => {
                // The start screen leaves the last stored session to reopen on launch.
                if sessions.is_empty() {
                    self.edit_window(|window| window.last_session = None, cx);
                }
                None
            }
        };
        // In the order they were read: a portrait may take its image from a row's.
        let pictures = self.cache_pictures(pictures);
        let portraits = self.cache_pictures(portraits);
        self.publish_sessions(sessions, pictures, portraits, left.as_deref(), window, cx);
        if let Some(focus) = focus_after_delete {
            window.focus(&focus, cx);
        } else if left.as_deref() != self.open_session_id() {
            // Opening a session from its row is done to write in it. A row keeps the keyboard when
            // the sessions are only listed again. A question asked on the way leaves no focus.
            let from_its_row = self.sidebar.read(cx).open_row_focused(window);
            if from_its_row || window.focused(cx).is_none() {
                self.focus_shown_chat(window, cx);
            }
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

    /// Queues `write` through [`AppView::write`] as the change `asked` to the sessions, then hands
    /// `done` what it returned, or `failed` the message of why it failed, which is logged as
    /// `operation`.
    pub(super) fn write_sessions<T: Send + 'static, E: Into<anyhow::Error> + 'static>(
        &mut self,
        operation: &'static str,
        asked: SessionWrite,
        write: impl FnOnce(&mut Database) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        failed: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Asked {
        let asked = self.write(
            asked,
            write,
            move |view, written, window, cx| {
                match written {
                    Ok(written) => done(view, written, window, cx),
                    Err(error) => {
                        tracing::error!(operation, error = %error_chain(error.as_ref()), "app_view.sessions");
                        failed(view, format!("{error:#}"), window, cx);
                    }
                }
                view.publish_opening(cx);
            },
            cx,
        );
        self.publish_opening(cx);
        asked
    }

    /// Tells the chat whether sessions are being read or stored, which may be about to open one.
    fn publish_opening(&self, cx: &mut Context<Self>) {
        let opening =
            self.sessions_opening.is_some() || self.work.last_asked::<SessionWrite>().is_some();
        self.chat
            .update(cx, |chat, cx| chat.set_opening(opening, cx));
    }

    pub(super) fn fail_in_sidebar(&mut self, message: String, cx: &mut Context<Self>) {
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.fail(message, cx));
    }

    /// Stores a session with the saved default persona, then sends the draft once it opens. A
    /// failure is said on the start screen, or in a toast when another session is shown or about
    /// to be.
    pub(super) fn create_session_for_draft(&mut self, cx: &mut Context<Self>) {
        let config_path = self.config_path(cx);
        self.write_sessions(
            "create",
            SessionWrite::CreateForDraft,
            move |db| create_session_from_config(db, &config_path),
            |view, id, _, cx| {
                view.session_for_draft = Some(id.clone());
                view.show_session_from_start(id, cx);
            },
            |view, message, window, cx| {
                let writes =
                    |is_opening: fn(&SessionWrite) -> bool| view.work.asked().any(is_opening);
                // The message goes along into the chat once that is stored, and stays where it is
                // when it is not.
                let left = if writes(|asked| matches!(asked, SessionWrite::CreateChat(_))) {
                    "It is still in the message field.".to_owned()
                } else if view.current_opening() != Opening::Nothing
                    || writes(|asked| matches!(asked, SessionWrite::JumpTo { .. }))
                {
                    format!("It was left {}.", view.place_of_message(None, cx))
                } else {
                    view.chat
                        .update(cx, |chat, cx| chat.show_error(message, cx));
                    return;
                };
                let report = format!("{left}\n\n{message}");
                feedback::failure(MESSAGE_NOT_SENT, report, window, cx);
            },
            cx,
        );
    }

    /// Whether the session created for the message sent on the start screen is being read, after
    /// which the message is sent there.
    pub(super) fn is_opening_for_draft(&self) -> bool {
        self.session_for_draft.is_some() && self.work.is_reading(&Read::Sessions)
    }

    /// Opens session `id`, just created from the start screen, with the message typed there. While
    /// the session of a message being sent is about to open, that one opens with it instead.
    pub(super) fn show_session_from_start(&mut self, id: String, cx: &mut Context<Self>) {
        let id = self.session_for_draft.clone().unwrap_or(id);
        self.chat
            .update(cx, |chat, _| chat.send_start_draft_to(id.clone()));
        self.show_sessions(Opening::Session(id), cx);
    }

    pub(super) fn rename_session(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let (id, name) = (id.to_owned(), name.to_owned());
        let (renamed, typed) = (id.clone(), name.clone());
        self.write_sessions(
            "rename",
            SessionWrite::Rename {
                session: id.clone(),
                name: name.clone(),
            },
            move |db| sessions_store::rename_session(db, &id, &name),
            move |view, (), window, cx| {
                view.sidebar.update(cx, |sidebar, cx| {
                    sidebar.finish_rename(&renamed, &typed, window, cx)
                });
                view.relist_sessions(cx);
            },
            |view, message, _, cx| view.fail_in_sidebar(message, cx),
            cx,
        );
    }

    /// Deleting the open session opens the most recent one that remains. What it had not stored
    /// goes with it.
    pub(super) fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.deleted_row = Some(id.clone());
        let deleted = id.clone();
        self.write_sessions(
            "delete",
            SessionWrite::Delete(id.clone()),
            move |db| db.delete_session(&deleted),
            move |view, (), window, cx| {
                view.chat
                    .update(cx, |chat, cx| chat.forget_deleted(&id, window, cx));
                view.composer_chips(cx)
                    .update(cx, |chips, _| chips.forget_note(&id));
                view.forget_refused_note(&id);
                let opening = match view.current_opening() {
                    Opening::Session(open) if open == id => Opening::MostRecent,
                    opening => opening,
                };
                view.show_sessions(opening, cx);
            },
            |view, message, _, cx| view.fail_in_sidebar(message, cx),
            cx,
        );
    }

    /// Shows `sessions` with their characters' `pictures` and the open one with its authors'
    /// `portraits` in both panes. `left` is the session shown until now.
    fn publish_sessions(
        &mut self,
        sessions: Vec<SessionSummary>,
        pictures: HashMap<CharacterId, Arc<Image>>,
        portraits: HashMap<PortraitId, Arc<Image>>,
        left: Option<&str>,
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
                    portraits,
                    speaker_mode: open.speaker_mode,
                    next_speaker: open.next_speaker.clone(),
                    character_deleted: open.character_deleted,
                    role_problem: open.role_problem.clone().map(Into::into),
                })
        });
        // Asked before the chat shows the session, which may start the next turn.
        let in_a_turn =
            left.is_some() && left == self.open_session_id() && self.chat.read(cx).is_generating();
        let lost = self.chat.update(cx, |chat, cx| {
            chat.show(shown, window, cx);
            let listed: Vec<&str> = sessions.iter().map(|it| it.id.as_str()).collect();
            chat.keep_only(&listed, left, window, cx)
        });
        // The sidebar still lists the sessions that are gone, by name.
        for (session, message) in lost {
            let place = self.place_of_message(Some(&session), cx);
            let report = format!("It was left {place}, which is no longer there.\n\n{message}");
            feedback::failure_to_go_by(MESSAGE_NOT_SENT, report, window, cx);
        }
        // A search replaces the hits under the pointer and why one did not open, which no message
        // stored in a turn may do. The listing after the turn searches for what it stored.
        let searches_again = !in_a_turn || self.sidebar.read(cx).lists_otherwise(&sessions);
        self.show_in_sidebar(sessions, pictures, cx);
        if searches_again {
            self.search_messages_again(cx);
        } else {
            // A turn starts only once no edit is open.
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.edit_ended(cx));
        }
        self.publish_replacements(cx);
        self.publish_sampling_chip(cx);
        self.publish_prompt_chip(cx);
        self.publish_world_book_chip(cx);
    }

    /// Lists `sessions` in the sidebar with their characters' `pictures`.
    fn show_in_sidebar(
        &mut self,
        sessions: Vec<SessionSummary>,
        pictures: HashMap<CharacterId, Arc<Image>>,
        cx: &mut Context<Self>,
    ) {
        let open_id = self.open.as_ref().map(|open| open.id.clone());
        self.portraits.prune();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.show(sessions, open_id, pictures, cx)
        });
    }
}
