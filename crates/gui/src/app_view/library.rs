//! Opening the Library, and the database work behind what it asks for.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::characters::{self, PictureError};
use adamantine_app::preset_store::PresetSaveError;
use adamantine_core::character::CharacterId;
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, StoredPicture};
use anyhow::Context as _;
use gpui::{App, Context, Entity, Image, PathPromptOptions, Window, prelude::*};
use uuid::Uuid;

use super::characters::CardWrite;
use super::global_presets::PendingEditor;
use super::modals::{Modal, Newcomer};
use super::work::{Read, in_window};
use super::{AppView, feedback, system_prompts};
use crate::library::{
    Arrival, BadName, CardGridHost, EditorStart, Library, LibraryEvent, PictureRequest, Refusal,
    SystemPromptEditorStart, SystemPromptSaved, ThemeEditorStart,
};
use crate::portrait::PortraitId;
use crate::settings_modal::Section;

/// What an editor says about its draft, which `error` kept from being stored.
pub(super) fn refusal(error: &anyhow::Error) -> Refusal {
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
    Preset(EditorStart),
    /// The editor of an instruct, context or reasoning preset.
    GlobalPreset(PendingEditor),
    /// The editor of a system prompt: see [`AppView::open_system_prompt_editor`].
    Prompt(SystemPromptEditorStart, SystemPromptSaved),
    /// The theme editor, from Settings.
    Theme(ThemeEditorStart),
    Character(CharacterId),
    NewCharacter,
    /// The editor of the default persona, from Settings.
    DefaultPersona(PersonaId),
    NewMacro,
    /// The editor of a stored World book at the entry in position `entry` of its list.
    WorldBook {
        id: Uuid,
        entry: Option<usize>,
    },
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

/// Stores `png` as the picture of `target` and returns it as stored.
fn replace_picture(
    db: &Database,
    target: &PortraitId,
    png: &[u8],
) -> anyhow::Result<StoredPicture> {
    match target {
        PortraitId::Character(id) => db.set_character_picture(id, png),
        PortraitId::Persona(id) => db.set_persona_picture(id, png),
    }
    .context("Could not store the picture")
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

    /// Opens the Library at a system prompt editor. Every save passes the stored UUID to
    /// `on_saved`, with the editor still open when the form changed meanwhile. Cancelling drops the
    /// callback.
    pub fn open_system_prompt_editor(
        &mut self,
        start: SystemPromptEditorStart,
        on_saved: SystemPromptSaved,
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
            LibraryStart::Preset(start @ EditorStart::Unsaved(_)) => {
                library.update(cx, |library, cx| {
                    library.edit_preset_from_outside(start, window, cx);
                });
                false
            }
            LibraryStart::Preset(stored @ EditorStart::Stored(_)) => {
                self.show_library_presets(&library, Some(stored), cx);
                true
            }
            LibraryStart::GlobalPreset(pending) => {
                self.pending_global_editor = Some(pending);
                self.show_library_global_presets(&library, cx);
                true
            }
            LibraryStart::Prompt(start @ SystemPromptEditorStart::New, on_saved) => {
                let opened = library.update(cx, |library, cx| {
                    library.edit_system_prompt_from_outside(start, on_saved, window, cx)
                });
                if let Err(refused) = opened {
                    system_prompts::prompt_editor_refused(refused, window, cx);
                }
                false
            }
            LibraryStart::Prompt(stored, on_saved) => {
                self.show_library_system_prompts(&library, Some((stored, on_saved)), cx);
                true
            }
            LibraryStart::Theme(start) => {
                let arrival = Arrival::Settings(Section::Appearance);
                library.update(cx, |library, cx| {
                    library.edit_theme_from_outside(start, arrival, window, cx);
                });
                false
            }
            LibraryStart::Character(id) => {
                self.edit_character(&library, id, Arrival::Outside, cx);
                true
            }
            LibraryStart::NewCharacter => {
                library.update(cx, |library, cx| {
                    library.open_new_character(Arrival::Outside, window, cx);
                });
                false
            }
            LibraryStart::DefaultPersona(id) => {
                self.edit_persona(&library, id, Arrival::Settings(Section::General), cx);
                true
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
                        Read::NextRow,
                        || anyhow::Ok(()),
                        move |_, _, window, cx| {
                            library
                                .update(cx, |library, cx| library.open_stored(&*open, window, cx))
                                .ok();
                        },
                        cx,
                    );
                }
                LibraryEvent::SectionChosen => view.work.forget_what_opens_next(),
                LibraryEvent::LoadPictures(requests) => {
                    view.load_card_pictures(library, requests.clone(), cx);
                }
                LibraryEvent::ChangePicture(target) => {
                    view.change_picture(target.clone(), cx);
                }
                LibraryEvent::DeleteCard(card) => {
                    view.confirm_card_deletion(library, card.clone(), cx);
                }
                LibraryEvent::ChooseDraftPicture(requester) => {
                    view.choose_draft_picture(library, *requester, cx);
                }
                LibraryEvent::Character(request) => {
                    view.library_character_request(library, request, cx);
                }
                LibraryEvent::Persona(request) => {
                    view.library_persona_request(library, request, cx);
                }
                LibraryEvent::SamplingPreset(request) => {
                    view.library_preset_request(library, request, cx);
                }
                LibraryEvent::InstructPreset(change) => {
                    view.library_global_preset_request(library, change, window, cx);
                }
                LibraryEvent::ContextPreset(change) => {
                    view.library_global_preset_request(library, change, window, cx);
                }
                LibraryEvent::ReasoningPreset(change) => {
                    view.library_global_preset_request(library, change, window, cx);
                }
                LibraryEvent::SystemPrompt(request) => {
                    view.library_system_prompt_request(library, request.clone(), cx);
                }
                LibraryEvent::RegexRule(request) => {
                    view.library_regex_request(library, request, window, cx);
                }
                LibraryEvent::Macro(request) => {
                    view.library_macro_request(library, request, window, cx);
                }
                LibraryEvent::WorldBook(request) => {
                    view.library_world_book_request(library, request, cx);
                }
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
        self.show_library_presets(&library, None, cx);
        self.pending_global_editor = None;
        self.show_library_global_presets(&library, cx);
        self.show_library_system_prompts(&library, None, cx);
        self.show_library_regex_rules(&library, cx);
        self.show_library_macros(&library, cx);
        self.show_library_world_books(&library, cx);
        self.show_library_themes(&library, cx);
        self.reload_library_entries(cx);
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

    /// Drops a Library that was never shown, because the read its editor waited for failed.
    pub(super) fn abandon_hidden_library(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.library_shown() {
            self.close_modal(library.entity_id(), window, cx);
        }
    }

    /// Reads the characters and personas that the open Library and the wizard list, off the
    /// foreground thread.
    pub(super) fn reload_library_entries(&mut self, cx: &mut Context<Self>) {
        if self.library().is_none() && self.new_chat_wizard().is_none()
            || self.session.open.is_none()
        {
            return;
        }
        self.read(
            Read::LibraryCards,
            characters::list_library,
            |view, entries, window, cx| {
                if let Err(error) = &entries {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.library_list");
                }
                view.relist_new_chat(&entries, window, cx);
                if let Some(library) = view.library() {
                    library.update(cx, |library, cx| library.load(entries, cx));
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
    fn change_picture(&mut self, target: PortraitId, cx: &mut Context<Self>) {
        self.choose_picture(
            Read::CardPicture(target.clone()),
            move |view, chosen, window, cx| match chosen {
                Ok(Some(png)) => view.store_picture(target, png, cx),
                Ok(None) => view.finish_picture_change(target, Ok(None), window, cx),
                Err(error) => view.finish_picture_change(target, Err(error), window, cx),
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

    fn store_picture(&mut self, target: PortraitId, png: Vec<u8>, cx: &mut Context<Self>) {
        let stored = target.clone();
        self.write(
            CardWrite::ChangePicture(target.clone(), png.clone()),
            move |db| replace_picture(db, &target, &png),
            move |view, outcome, window, cx| {
                view.finish_picture_change(stored, outcome.map(Some), window, cx);
            },
            cx,
        );
    }

    /// Shows the outcome of a picture change: `None` when the user chose no file. A failure
    /// whose Library has been closed is a toast.
    fn finish_picture_change(
        &mut self,
        target: PortraitId,
        outcome: anyhow::Result<Option<StoredPicture>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = self.library().cloned();
        match outcome {
            Ok(Some(StoredPicture { key, png })) => {
                let picture = self.portraits.get_or_load(&key, || Ok(Some(png)));
                if let Some(library) = library {
                    library.update(cx, |library, cx| {
                        library.show_changed_picture(target, picture, cx);
                    });
                }
                self.relist_sessions(cx);
            }
            Ok(None) => {
                if let Some(library) = library {
                    library.update(cx, |library, cx| library.cancel_picture_change(cx));
                }
            }
            Err(error) => {
                tracing::warn!(
                    id = %target.uuid(),
                    error = %error_chain(error.as_ref()),
                    "app_view.change_picture"
                );
                let message = format!("{error:#}");
                match library {
                    Some(library) => library.update(cx, |library, cx| {
                        library.fail_picture_change(target, message, cx);
                    }),
                    None => {
                        feedback::failure("Could not change the picture", message, window, cx);
                    }
                }
            }
        }
    }
}
