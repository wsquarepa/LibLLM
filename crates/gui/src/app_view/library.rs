//! Opening the Library, and the database work behind what it asks for.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::{self, PictureError, RoleId, RoleSaveError};
use adamantine_app::preset_store::PresetSaveError;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, StoredPicture};
use anyhow::Context as _;
use gpui::{App, Context, Entity, Image, PathPromptOptions, Window, prelude::*};
use uuid::Uuid;

use super::library_changes::read_list;
use super::modals::{Modal, Newcomer};
use super::work::{Read, in_window};
use super::{AppView, feedback};
use crate::file_dialog::answer;
use crate::library::editing::{Arrival, EditorRefused};
use crate::library::editor::{BadName, Refusal};
use crate::library::grid::CardGridHost;
use crate::library::request::{LibraryRequest, StoredList};
use crate::library::world_book_draft::WorldBookDraft;
use crate::library::{Kind, Library, LibraryEvent, PictureRequest};
use crate::portrait::PortraitId;

pub(super) const PICTURE_NOT_CHANGED: &str = "Could not change the picture";

/// Why the name of a character or persona kept it from being stored, when `error` is about that.
fn role_name_refusal<Id: RoleId + Send + Sync + 'static>(error: &anyhow::Error) -> Option<Refusal> {
    match error.downcast_ref::<RoleSaveError<Id>>()? {
        RoleSaveError::NameRequired => Some(Refusal::Name(
            BadName::Missing,
            "Name is required".to_owned(),
        )),
        RoleSaveError::NameTaken { name } => {
            let reason = format!("A {} named {name} already exists", Id::KIND);
            Some(Refusal::Name(BadName::Taken, reason))
        }
        RoleSaveError::NotFound { .. }
        | RoleSaveError::Storage { .. }
        | RoleSaveError::NotStored { .. } => None,
    }
}

const FIX_THE_ERRORS: &str = "Fix the errors to save.";

/// What an editor says about its draft, which `error` kept from being stored.
pub(super) fn refusal(error: &anyhow::Error) -> Refusal {
    let of_a_role =
        role_name_refusal::<CharacterId>(error).or_else(|| role_name_refusal::<PersonaId>(error));
    if let Some(refusal) = of_a_role {
        return refusal;
    }
    let stored = match error.downcast_ref() {
        Some(PresetSaveError::Database(error)) => Some(error),
        // The editor lists the errors; the error's own message is for where nothing does.
        Some(PresetSaveError::Blocked { .. }) => {
            return Refusal::Listed(FIX_THE_ERRORS);
        }
        None => error.downcast_ref(),
    };
    let reason = format!("{error:#}");
    match stored {
        Some(DbError::NameInUse { .. }) => Refusal::Name(BadName::Taken, reason),
        Some(DbError::BlankName { .. }) => Refusal::Name(BadName::Missing, reason),
        Some(DbError::InvalidMacroName { reason: rule, .. }) => {
            Refusal::Name((*rule).into(), reason)
        }
        _ => Refusal::Form(reason),
    }
}

/// What is said of an editor asked for from outside the Library that did not open.
pub(super) struct EditorWords {
    pub(super) not_opened: &'static str,
    not_listed: &'static str,
    not_stored: &'static str,
}

pub(super) const PRESET_EDITOR: EditorWords = EditorWords {
    not_opened: "Could not open the preset editor",
    not_listed: "The presets could not be listed.",
    not_stored: "The preset no longer exists",
};

pub(super) const SYSTEM_PROMPT_EDITOR: EditorWords = EditorWords {
    not_opened: "Could not open the system prompt editor",
    not_listed: "The system prompts could not be listed.",
    not_stored: "The system prompt no longer exists",
};

/// Says why the editor did not open, when it was refused.
pub(super) fn say_if_refused(
    opened: Result<(), EditorRefused>,
    words: &EditorWords,
    window: &mut Window,
    cx: &mut App,
) {
    let Err(refused) = opened else {
        return;
    };
    let (title, reason) = match refused {
        EditorRefused::Busy => (
            words.not_opened,
            "The Library has an editor or an import open.",
        ),
        EditorRefused::NotListed => (words.not_opened, words.not_listed),
        EditorRefused::Locked => (words.not_opened, "It is locked."),
        EditorRefused::NotStored => (
            words.not_stored,
            "It was deleted before its editor could open.",
        ),
    };
    feedback::failure(title, reason, window, cx);
}

fn show_loaded_picture<H: CardGridHost>(
    host: &mut H,
    request: &PictureRequest,
    picture: Option<Arc<Image>>,
    cx: &mut Context<H>,
) {
    if host.card_grid_mut().show_loaded_picture(request, picture) {
        cx.notify();
    }
}

fn read_picture(db: &Database, request: &PictureRequest) -> Result<Option<Vec<u8>>, DbError> {
    let PictureRequest { target, key } = request;
    match target {
        PortraitId::Character(id) => db.load_character_picture_for_key(id, key),
        PortraitId::Persona(id) => db.load_persona_picture_for_key(id, key),
    }
}

/// The name of `file` as an error about it says it.
fn file_name(file: &Path) -> String {
    file.file_name().map_or_else(
        || file.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// What is shown when the picture file `name` cannot be used.
fn picture_refused(name: &str, error: PictureError) -> anyhow::Error {
    // The text shown leaves out the detected format and the decoder's own error, so these two
    // keep only the picture error's own message.
    match error {
        PictureError::UnsupportedFormat { .. } => {
            anyhow::Error::msg(format!("Could not use {name}: {error}."))
        }
        PictureError::Decode { .. } => anyhow::Error::msg(format!(
            "Could not use {name}: {error}. Choose a PNG, JPEG, or WebP picture."
        )),
        error => anyhow::Error::new(error).context(format!("Could not use {name}")),
    }
}

/// The picture in `file` as the PNG a picture is stored as. Every error names the file, as the
/// editor or the detail panel shows it.
fn read_picture_file(file: &Path) -> anyhow::Result<Vec<u8>> {
    let name = file_name(file);
    let bytes = std::fs::read(file).with_context(|| format!("Could not read {name}"))?;
    characters::encode_picture(&bytes).map_err(|error| {
        tracing::warn!(error = ?error, "app_view.picture_rejected");
        picture_refused(&name, error)
    })
}

/// Asks for one picture file with the platform's dialog, which cannot filter by type, so the
/// application crate decides which files it accepts. Resolves to `None` when the user chose
/// none.
fn prompt_for_picture(
    cx: &mut App,
) -> impl Future<Output = anyhow::Result<Option<PathBuf>>> + use<> {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Change picture".into()),
    });
    async move {
        let paths = answer(chosen)
            .await
            .context("The file dialog could not be opened")?;
        Ok(paths.and_then(|paths| paths.into_iter().next()))
    }
}

impl AppView {
    /// Whether `library`, which asked for something, is still the one that is open.
    pub(super) fn shows_library(&self, library: &Entity<Library>) -> bool {
        self.library() == Some(library)
    }

    /// Opens the Library, unless it is open, and runs `then` on it: [`Self::open_library_on`] for
    /// what needs no read of its own.
    pub(super) fn open_library(
        &mut self,
        then: impl FnOnce(&mut Library, &mut Window, &mut Context<Library>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.open_library_on(
            "Could not open the Library",
            |_| Ok::<_, DbError>(()),
            move |library, (), window, cx| then(library, window, cx),
            cx,
        );
    }

    /// Opens the Library, unless it is open, and gives `then` what `read` finds. What the Library
    /// lists is read on the same connection, and the dialog opens in the update that shows all of
    /// it, so its first frame is final. A Library that is open lists every change already, once
    /// those asked for before are stored, which this waits for.
    ///
    /// Nothing opens once the user went to another modal or another section meanwhile. When the
    /// database cannot be opened or `read` fails, a toast titled `failed` says why and nothing
    /// opens; a list that cannot be read says so in its own section.
    pub(super) fn open_library_on<T, E>(
        &mut self,
        failed: &'static str,
        read: impl FnOnce(&Database) -> Result<T, E> + Send + 'static,
        then: impl FnOnce(&mut Library, T, &mut Window, &mut Context<Library>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        E: From<DbError> + Into<anyhow::Error> + 'static,
    {
        if self.session.open.is_none() {
            return;
        }
        let lists: &[StoredList] = match self.library() {
            Some(_) => &[],
            None => &StoredList::ALL,
        };
        let config_path = self.config_path(cx);
        self.read_to_open(
            move |db| {
                let start = read(db)?;
                let listings: Vec<_> = lists
                    .iter()
                    .map(|list| read_list(db, &config_path, *list))
                    .collect();
                Ok::<_, E>((start, listings))
            },
            move |view, read, window, cx| {
                let (start, listings) = match read {
                    Ok(read) => read,
                    Err(error) => {
                        tracing::warn!(failed, error = %error_chain(error.as_ref()), "app_view.open_library");
                        feedback::failure(failed, format!("{error:#}"), window, cx);
                        return;
                    }
                };
                let open = view.library().cloned();
                let Some(library) = open.or_else(|| view.show_library(window, cx)) else {
                    return;
                };
                for listing in listings {
                    view.show_listing(listing, window, cx);
                }
                library.update(cx, |library, cx| then(library, start, window, cx));
            },
            cx,
        );
    }

    /// Opens the Library at the editor that `open` opens in it, or says with `words` why that did
    /// not open.
    pub(super) fn open_library_editor(
        &mut self,
        words: &'static EditorWords,
        open: impl FnOnce(&mut Library, &mut Window, &mut Context<Library>) -> Result<(), EditorRefused>
        + 'static,
        cx: &mut Context<Self>,
    ) {
        self.open_library(
            move |library, window, cx| {
                let opened = open(library, window, cx);
                say_if_refused(opened, words, window, cx);
            },
            cx,
        );
    }

    /// Opens the Library on its Regex rules.
    pub(super) fn open_regex_rules(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.open_library(
            |library, window, cx| library.switch_kind(Kind::RegexRule, window, cx),
            cx,
        );
    }

    /// Opens the Library, over the new-chat wizard or in place of any other modal, with the focus
    /// in its filter. `None` when it cannot open now: see [`Self::make_way`].
    fn show_library(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Library>> {
        let returns_focus = self.make_way(Newcomer::Library, window, cx)?;
        let operations = self.data_operations.clone();
        let settings = self.settings.clone();
        let library = cx.new(|cx| Library::new(operations, settings, window, cx));
        let events = cx.subscribe_in(
            &library,
            window,
            |view, library, event: &LibraryEvent, window, cx| match event {
                LibraryEvent::OnceStored(open) => {
                    let open = Rc::clone(open);
                    view.open_library(
                        move |library, window, cx| library.open_stored(&*open, window, cx),
                        cx,
                    );
                }
                LibraryEvent::SectionChosen => {
                    view.work.forget_read(&Read::OpensNext);
                }
                LibraryEvent::LoadPictures(requests) => {
                    view.load_card_pictures(library, requests.clone(), cx);
                }
                LibraryEvent::ChangePicture(target) => {
                    view.change_picture(library, target.clone(), cx);
                }
                LibraryEvent::ChooseDraftPicture(requester) => {
                    view.choose_draft_picture(library, *requester, cx);
                }
                LibraryEvent::OpenCard(source) => {
                    view.open_card(source.clone(), Arrival::List, cx);
                }
                LibraryEvent::EditWorldBook(id) => {
                    view.edit_world_book(*id, None, Arrival::List, cx);
                }
                LibraryEvent::Change(request) => view.change_library(library, request.clone(), cx),
                LibraryEvent::Export(request) => view.export_from_library(request.clone(), cx),
                LibraryEvent::Theme(request) => view.library_theme_request(request, window, cx),
                LibraryEvent::ThemeDraft(request) => {
                    view.theme_draft_request(library, request, window, cx);
                }
                LibraryEvent::TurnPromptPreview(wanted) => {
                    view.preview_turn_prompt(wanted, window, cx);
                }
                LibraryEvent::Close => {
                    view.close_modal(library.entity_id(), window, cx);
                }
                LibraryEvent::CloseWindow => view.close_after_library(window, cx),
                LibraryEvent::OpenSettings(section) => {
                    // A save that leads there can end beneath a question, which Settings would
                    // take the place of. The Library then stays, on its list.
                    if view.is_modal_on_top(library.entity_id(), window, cx) {
                        view.open_settings(*section, window, cx);
                    }
                }
                LibraryEvent::ImportFiles(paths) => {
                    view.import_files(paths.clone(), None, Arrival::List, window, cx);
                }
                LibraryEvent::ChooseImportFiles(kind) => {
                    view.choose_import_files(*kind, window, cx);
                }
            },
        );
        let modal = Modal::Library(library.clone());
        self.open_modal(modal, &returns_focus, events, window, cx);
        window.focus(&library.read(cx).filter_focus(cx), cx);
        self.show_library_themes(&library, cx);
        Some(library)
    }

    /// Shows the requested pictures that another view already holds, and reads the others off
    /// the foreground. One that cannot be read is logged and answered with no picture, which
    /// leaves its monogram.
    pub(super) fn load_card_pictures<H: CardGridHost>(
        &mut self,
        host: &Entity<H>,
        requests: Vec<PictureRequest>,
        cx: &mut Context<Self>,
    ) {
        let mut unread = Vec::new();
        for request in requests {
            match self.portraits.get(&request.key) {
                Some(picture) => host.update(cx, |host, cx| {
                    show_loaded_picture(host, &request, Some(picture), cx);
                }),
                None => unread.push(request),
            }
        }
        if unread.is_empty() || self.session.open.is_none() {
            return;
        }
        let key = Read::Pictures(host.entity_id(), unread.clone());
        let asked = unread.clone();
        let host = host.downgrade();
        self.read(
            key,
            move |db| {
                Ok::<_, DbError>(
                    unread
                        .into_iter()
                        .map(|request| {
                            let png = read_picture(db, &request);
                            (request, png)
                        })
                        .collect::<Vec<_>>(),
                )
            },
            move |view, read, _, cx| {
                let read = read.unwrap_or_else(|error| {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.library_pictures");
                    asked.into_iter().map(|request| (request, Ok(None))).collect()
                });
                for (request, png) in read {
                    let picture = view.portraits.get_or_load(&request.key, || png);
                    host.update(cx, |host, cx| {
                        show_loaded_picture(host, &request, picture, cx);
                    })
                    .ok();
                }
            },
            cx,
        );
    }

    /// Asks for a picture file and gives `show` the PNG it is stored as, converted off the
    /// foreground and out of the queue: a large picture takes most of a second. `show` hears
    /// `None` when the user chose no file, which leaves a read of `key` under way as it is.
    pub(super) fn choose_picture(
        &mut self,
        key: Read,
        show: impl FnOnce(&mut Self, anyhow::Result<Option<Vec<u8>>>, &mut Window, &mut Context<Self>)
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let choosing = prompt_for_picture(cx);
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let chosen = choosing.await;
            in_window(&this, window, cx, |view, window, cx| match chosen {
                Ok(Some(file)) => {
                    view.read_files(key, move || read_picture_file(&file).map(Some), show, cx);
                }
                Ok(None) => show(view, Ok(None), window, cx),
                Err(error) => show(view, Err(error), window, cx),
            });
        })
        .detach();
    }

    /// Asks for a picture file and stores it for `target` at once.
    fn change_picture(
        &mut self,
        library: &Entity<Library>,
        target: PortraitId,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.choose_picture(
            Read::CardPicture(target.clone()),
            move |view, chosen, window, cx| match chosen {
                Ok(Some(png)) => {
                    let request = LibraryRequest::ChangePicture(target, png);
                    view.store_library_change(library, request, None, cx);
                }
                Ok(None) => {
                    if let Some(library) = view.library() {
                        library.update(cx, |library, cx| library.cancel_picture_change(cx));
                    }
                }
                Err(error) => view.picture_change_failed(target, &error, window, cx),
            },
            cx,
        );
    }

    /// Drops the picture still being converted for `card`, as a save asked for now stores a later
    /// one, and lets `library` ask for another.
    pub(super) fn drop_picture_change(
        &mut self,
        library: &Entity<Library>,
        card: PortraitId,
        cx: &mut Context<Self>,
    ) {
        if self.work.forget_read(&Read::CardPicture(card)) {
            library.update(cx, |library, cx| library.cancel_picture_change(cx));
        }
    }

    /// Shows `picture` as the one of `card` now in the open Library and new-chat wizard.
    pub(super) fn show_stored_picture(
        &mut self,
        card: PortraitId,
        picture: StoredPicture,
        cx: &mut Context<Self>,
    ) {
        let StoredPicture { key, png } = picture;
        let picture = self.portraits.get_or_load(&key, || Ok(Some(png)));
        let stored = PictureRequest { target: card, key };
        if let Some(wizard) = self.new_chat_wizard() {
            wizard.update(cx, |wizard, cx| {
                wizard.show_changed_picture(stored.clone(), picture.clone(), cx);
            });
        }
        if let Some(library) = self.library() {
            library.update(cx, |library, cx| {
                library.show_changed_picture(stored, picture, cx);
            });
        }
    }

    /// Says in the open Library why the picture of `card` was not changed, or in a toast when none
    /// is open.
    pub(super) fn picture_change_failed(
        &mut self,
        card: PortraitId,
        error: &anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = format!("{error:#}");
        match self.library() {
            Some(library) => library.update(cx, |library, cx| {
                library.fail_picture_change(card, message, cx);
            }),
            None => feedback::failure(PICTURE_NOT_CHANGED, message, window, cx),
        }
    }

    /// Opens the Library at the editor of the World book `id` at the entry in position `entry` of
    /// its list (its first when that is past its end, or not given), leaving for where `arrival`
    /// says.
    pub(super) fn edit_world_book(
        &mut self,
        id: Uuid,
        entry: Option<usize>,
        arrival: Arrival,
        cx: &mut Context<Self>,
    ) {
        self.open_library_on(
            "Could not open the World book",
            move |db| db.get_worldbook(id),
            move |library, book, window, cx| {
                let draft = WorldBookDraft::stored(id, book);
                library.open_world_book_editor(draft, arrival, entry, window, cx);
            },
            cx,
        );
    }
}
