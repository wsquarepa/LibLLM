//! Opening the Library, and the database work behind what it asks for.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::{self, PictureError, RoleId, RoleSaveError};
use adamantine_app::preset_store::PresetSaveError;
use adamantine_app::sampling_presets;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::PresetKind;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, StoredPicture};
use anyhow::Context as _;
use gpui::{App, Context, Entity, Image, PathPromptOptions, Window, prelude::*};
use uuid::Uuid;

use super::modals::{Modal, Newcomer};
use super::work::{Read, in_window};
use super::{AppView, feedback};
use crate::library::{
    Arrival, BadName, CardGridHost, CardSource, EditorRefused, EditorStart, Kind, Library,
    LibraryEvent, LibraryRequest, OnSaved, PictureRequest, PresetDraft, Refusal, StoredList,
    SystemPromptEditorStart, ThemeEditorStart, WorldBookDraft, with_preset_kind,
};
use crate::portrait::PortraitId;
use crate::settings_modal::Section;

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

/// What an editor says about its draft, which `error` kept from being stored.
pub(super) fn refusal(error: &anyhow::Error) -> Refusal {
    let of_a_role =
        role_name_refusal::<CharacterId>(error).or_else(|| role_name_refusal::<PersonaId>(error));
    if let Some(refusal) = of_a_role {
        return refusal;
    }
    let stored = match error.downcast_ref() {
        Some(PresetSaveError::Database(error)) => Some(error),
        Some(PresetSaveError::Blocked { .. }) | None => error.downcast_ref(),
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

/// The editor that the Library opens at for a user who asked for it from outside. Finishing it
/// leads out of the Library, or back to Settings for what only Settings asks for.
pub(super) enum LibraryStart {
    Preset(EditorStart, Option<OnSaved>),
    /// The editor of a copy of a sampling preset, which only a save stores.
    PresetCopy(Uuid),
    /// The editor of an instruct, context or reasoning preset.
    GlobalPreset {
        kind: PresetKind,
        id: Uuid,
        arrival: Arrival,
    },
    /// The editor of a system prompt: see [`AppView::open_system_prompt_editor`].
    Prompt(SystemPromptEditorStart, OnSaved),
    /// The theme editor, from Settings.
    Theme(ThemeEditorStart),
    Card(PortraitId, Arrival),
    NewCharacter,
    NewMacro,
    /// The editor of a stored World book at the entry in position `entry` of its list.
    WorldBook {
        id: Uuid,
        entry: Option<usize>,
    },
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

const SYSTEM_PROMPT_EDITOR: EditorWords = EditorWords {
    not_opened: "Could not open the system prompt editor",
    not_listed: "The system prompts could not be listed.",
    not_stored: "The system prompt no longer exists",
};

/// Says why the editor did not open, when it was refused.
fn say_if_refused(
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
    target: PortraitId,
    picture: Option<Arc<Image>>,
    cx: &mut Context<H>,
) {
    if host.card_grid_mut().show_loaded_picture(target, picture) {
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
        let paths = match chosen.await {
            Ok(chosen) => chosen,
            Err(error) => Err(error.into()),
        }
        .context("The file dialog could not be opened")?;
        Ok(paths.and_then(|paths| paths.into_iter().next()))
    }
}

impl AppView {
    /// Whether `library`, which asked for something, is still the one that is open.
    pub(super) fn shows_library(&self, library: &Entity<Library>) -> bool {
        self.library() == Some(library)
    }

    /// The open Library, opened first at its default section when it is closed. `None` when it
    /// cannot be opened now.
    pub(super) fn open_library(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Library>> {
        if let Some(library) = self.library() {
            return Some(library.clone());
        }
        let library = self.hold_library(window, cx)?;
        self.reveal_library(&library, window, cx);
        Some(library)
    }

    /// Opens the Library on its Regex rules.
    pub(super) fn open_regex_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(library) = self.open_library(window, cx) {
            library.update(cx, |library, cx| {
                library.switch_kind(Kind::RegexRule, window, cx)
            });
        }
    }

    /// Opens the Library at a system prompt editor. Every save passes the stored UUID to
    /// `on_saved`, with the editor still open when the form changed meanwhile. Cancelling drops the
    /// callback.
    pub fn open_system_prompt_editor(
        &mut self,
        start: SystemPromptEditorStart,
        on_saved: OnSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_library_editing(LibraryStart::Prompt(start, on_saved), window, cx);
    }

    /// Opens the editor `start` asks for in the open Library, when that is free to, or in one
    /// opened for it. The first frame of a Library opened for it is always final: one whose editor
    /// needs a read (a stored object, or a listing) has no dialog until the read has opened the
    /// editor, so no other section is painted meanwhile. Why not open at the section with a
    /// loading line: the editor would then replace that line a frame or two later, which is the
    /// flash again.
    pub(super) fn open_library_editing(
        &mut self,
        start: LibraryStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.library().cloned();
        let Some(library) = open.or_else(|| self.hold_library(window, cx)) else {
            return;
        };
        let reads_first = match start {
            LibraryStart::Preset(start @ EditorStart::Unsaved(_), on_saved) => {
                library.update(cx, |library, cx| {
                    let opened = library
                        .edit_preset_from_outside(start, window, cx)
                        .map(|()| library.tell_when_saved(on_saved));
                    say_if_refused(opened, &PRESET_EDITOR, window, cx);
                });
                false
            }
            LibraryStart::Preset(stored @ EditorStart::Stored(_), on_saved) => {
                let list = StoredList::SamplingPresets;
                let open =
                    move |library: &mut Library, window: &mut Window, cx: &mut Context<_>| {
                        let opened = library
                            .edit_preset_from_outside(stored, window, cx)
                            .map(|()| library.tell_when_saved(on_saved));
                        say_if_refused(opened, &PRESET_EDITOR, window, cx);
                    };
                self.open_from_list(&library, list, open, cx);
                true
            }
            LibraryStart::PresetCopy(id) => {
                self.read_then_open(
                    &library,
                    "Could not duplicate the preset",
                    move |db| sampling_presets::copy_of(db, id),
                    |library, (name, params), window, cx| {
                        let copy = PresetDraft {
                            id: None,
                            name,
                            params,
                        };
                        let start = EditorStart::Unsaved(copy);
                        let opened = library.edit_preset_from_outside(start, window, cx);
                        say_if_refused(opened, &PRESET_EDITOR, window, cx);
                    },
                    cx,
                );
                true
            }
            LibraryStart::GlobalPreset { kind, id, arrival } => {
                let open =
                    move |library: &mut Library, window: &mut Window, cx: &mut Context<_>| {
                        let opened = with_preset_kind!(kind, T => {
                            library.edit_global_from_outside::<T>(id, arrival, window, cx)
                        });
                        say_if_refused(opened, &PRESET_EDITOR, window, cx);
                    };
                self.open_from_list(&library, StoredList::GlobalPresets(kind), open, cx);
                true
            }
            LibraryStart::Prompt(start @ SystemPromptEditorStart::New, on_saved) => {
                library.update(cx, |library, cx| {
                    let opened = library
                        .edit_system_prompt_from_outside(start, window, cx)
                        .map(|()| library.tell_when_saved(Some(on_saved)));
                    say_if_refused(opened, &SYSTEM_PROMPT_EDITOR, window, cx);
                });
                false
            }
            LibraryStart::Prompt(stored, on_saved) => {
                let open =
                    move |library: &mut Library, window: &mut Window, cx: &mut Context<_>| {
                        let opened = library
                            .edit_system_prompt_from_outside(stored, window, cx)
                            .map(|()| library.tell_when_saved(Some(on_saved)));
                        say_if_refused(opened, &SYSTEM_PROMPT_EDITOR, window, cx);
                    };
                self.open_from_list(&library, StoredList::SystemPrompts, open, cx);
                true
            }
            LibraryStart::Theme(start) => {
                let arrival = Arrival::Settings(Section::Appearance);
                library.update(cx, |library, cx| {
                    library.edit_theme_from_outside(start, arrival, window, cx);
                });
                false
            }
            LibraryStart::Card(card, arrival) => {
                self.open_card(&library, CardSource::Stored(card), arrival, cx);
                true
            }
            LibraryStart::NewCharacter => {
                library.update(cx, |library, cx| {
                    library.new_character(Arrival::Outside, window, cx);
                });
                false
            }
            LibraryStart::NewMacro => {
                library.update(cx, |library, cx| {
                    library.new_macro(Arrival::Outside, window, cx);
                });
                false
            }
            LibraryStart::WorldBook { id, entry } => {
                self.edit_world_book(&library, id, entry, Arrival::Outside, cx);
                true
            }
        };
        if !reads_first {
            self.reveal_library(&library, window, cx);
        }
    }

    /// Lists `list` again in `library`, then opens there the editor `open` fills from its rows.
    fn open_from_list(
        &mut self,
        library: &Entity<Library>,
        list: StoredList,
        open: impl FnOnce(&mut Library, &mut Window, &mut Context<Library>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let show = move |view: &mut Self, listing, window: &mut Window, cx: &mut Context<Self>| {
            view.show_listing(listing, window, cx);
            library.update(cx, |library, cx| open(library, window, cx));
            view.reveal_library(&library, window, cx);
        };
        self.read_library_list(Read::OpensNext, list, show, cx);
    }

    /// Takes a new Library into the slot, over the new-chat wizard or in place of any other modal,
    /// and lists in it what is stored. [`Self::reveal_library`] shows it. `None` when it cannot
    /// open now: see [`Self::make_way`].
    fn hold_library(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Library>> {
        self.session.open.as_ref()?;
        let returns_focus = self.make_way(Newcomer::Library, window, cx)?;
        let operations = self.data_operations.clone();
        let settings = self.settings.clone();
        let library = cx.new(|cx| Library::new(operations, settings, window, cx));
        let events = cx.subscribe_in(
            &library,
            window,
            |view, library, event: &LibraryEvent, window, cx| match event {
                LibraryEvent::OnceStored(open) => {
                    let library = library.downgrade();
                    let open = Rc::clone(open);
                    view.read_files(
                        Read::OpensNext,
                        || anyhow::Ok(()),
                        move |_, _, window, cx| {
                            library
                                .update(cx, |library, cx| library.open_stored(&*open, window, cx))
                                .ok();
                        },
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
                    view.open_card(library, source.clone(), Arrival::List, cx);
                }
                LibraryEvent::EditWorldBook(id) => {
                    view.edit_world_book(library, *id, None, Arrival::List, cx);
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
                LibraryEvent::CloseWindow => view.close_window(window, cx),
                LibraryEvent::OpenSettings(section) => {
                    view.open_settings(*section, window, cx);
                }
                LibraryEvent::ImportFiles(paths) => {
                    view.import_files(paths.clone(), None, Arrival::List, window, cx);
                }
                LibraryEvent::ChooseImportFiles(kind) => {
                    view.choose_import_files(*kind, window, cx);
                }
            },
        );
        self.hold_modal(Modal::Library(library.clone()), returns_focus, events);
        self.read_library_lists(StoredList::ALL, cx);
        self.show_library_themes(&library, cx);
        Some(library)
    }

    /// Shows the Library if it has no dialog yet. The focus goes to the editor the start opened,
    /// or else to the filter.
    pub(super) fn reveal_library(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = window.focused(cx);
        if !self.show_modal(library.entity_id(), window, cx) {
            return;
        }
        match focused.filter(|_| library.read(cx).holds_editor_or_import()) {
            Some(editing) => window.focus(&editing, cx),
            None => window.focus(&library.read(cx).filter_focus(cx), cx),
        }
    }

    /// Reads what an editor starts on, opens it in `library` with `open` and shows that Library.
    /// When it cannot be read, a toast titled `failed` says why, and a Library that was only held
    /// for the editor is dropped: [`Self::open_library`] would give it to every later start.
    pub(super) fn read_then_open<T, E>(
        &mut self,
        library: &Entity<Library>,
        failed: &'static str,
        read: impl FnOnce(&Database) -> Result<T, E> + Send + 'static,
        open: impl FnOnce(&mut Library, T, &mut Window, &mut Context<Library>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        E: From<DbError> + Into<anyhow::Error> + 'static,
    {
        let library = library.clone();
        self.read(
            Read::OpensNext,
            read,
            move |view, start, window, cx| match start {
                Ok(start) => {
                    library.update(cx, |library, cx| open(library, start, window, cx));
                    view.reveal_library(&library, window, cx);
                }
                Err(error) => {
                    tracing::warn!(failed, error = %error_chain(error.as_ref()), "app_view.open_library_editor");
                    feedback::failure(failed, format!("{error:#}"), window, cx);
                    if !view.library_shown() {
                        view.close_modal(library.entity_id(), window, cx);
                    }
                }
            },
            cx,
        );
    }

    /// Shows the requested pictures that another view already holds, and reads the others off
    /// the foreground. One that cannot be read is logged and leaves its monogram.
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
                    show_loaded_picture(host, request.target, Some(picture), cx);
                }),
                None => unread.push(request),
            }
        }
        if unread.is_empty() || self.session.open.is_none() {
            return;
        }
        let key = Read::Pictures(host.entity_id(), unread.clone());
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
                let read = match read {
                    Ok(read) => read,
                    Err(error) => {
                        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.library_pictures");
                        return;
                    }
                };
                for (request, png) in read {
                    let picture = view.portraits.get_or_load(&request.key, || png);
                    host.update(cx, |host, cx| {
                        show_loaded_picture(host, request.target, picture, cx);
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

    /// Shows `picture` as the one of `card` now in the open Library.
    pub(super) fn show_stored_picture(
        &mut self,
        card: PortraitId,
        picture: StoredPicture,
        cx: &mut Context<Self>,
    ) {
        let StoredPicture { key, png } = picture;
        let picture = self.portraits.get_or_load(&key, || Ok(Some(png)));
        if let Some(library) = self.library() {
            library.update(cx, |library, cx| {
                library.show_changed_picture(card, picture, cx);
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

    /// Reads the book and opens the editor on it at the entry in position `entry` of its list
    /// (its first when that is past its end, or not given), leaving for where `arrival` says.
    fn edit_world_book(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        entry: Option<usize>,
        arrival: Arrival,
        cx: &mut Context<Self>,
    ) {
        self.read_then_open(
            library,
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
