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
use gpui::{App, Context, Entity, FocusHandle, Image, PathPromptOptions, Window, prelude::*};
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogId;
use uuid::Uuid;

use super::characters::CardWrite;
use super::global_presets::PendingEditor;
use super::work::{Read, in_window};
use super::{AppView, feedback, system_prompts};
use crate::dialog_controls::modal_frame;
use crate::library::{
    Arrival, BadName, CardGridHost, DIALOG_MINIMUM_SIZE, EditorStart, Library, LibraryEvent,
    PictureRequest, Refusal, SystemPromptEditorStart, SystemPromptSaved, ThemeEditorStart,
};
use crate::portrait::PortraitId;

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

pub(super) enum LibraryStart {
    Browse,
    Preset(EditorStart),
    /// The editor of an instruct, context or reasoning preset.
    GlobalPreset(PendingEditor),
    Prompt(SystemPromptEditorStart, SystemPromptSaved),
    /// The theme editor, which finishing leaves as the arrival says.
    Theme(ThemeEditorStart, Arrival),
    /// The editor of a character or persona, which finishing leaves as the arrival says.
    Card(CardStart, Arrival),
    /// A new Macro draft, which finishing it leaves for the composer.
    NewMacro,
    /// The editor of a stored World book at the entry in position `entry` of its list, which
    /// finishing leaves for the chat.
    WorldBook {
        id: Uuid,
        entry: Option<usize>,
    },
}

impl LibraryStart {
    /// Whether the start has to read what it opens an editor on before it can open it. The
    /// Library then stays unshown until that read lands, so that its first frame is the editor.
    fn reads_before_opening(&self) -> bool {
        match self {
            Self::Browse | Self::Theme(..) | Self::NewMacro => false,
            Self::Preset(start) => matches!(start, EditorStart::Stored(_)),
            Self::GlobalPreset(_) | Self::WorldBook { .. } => true,
            Self::Prompt(start, _) => !matches!(start, SystemPromptEditorStart::New),
            Self::Card(start, _) => !matches!(start, CardStart::NewCharacter),
        }
    }
}

/// Where the Library is shown.
pub(super) enum LibraryDialog {
    /// Nowhere yet, because the editor it starts on is still being read. Showing it earlier would
    /// paint its default section for the time the read takes.
    Awaited {
        /// What gets the focus back when the Library closes.
        returns_focus: FocusHandle,
    },
    Open(DialogId),
}

/// A [`LibraryStart`] split by the section that opens it, each of which waits for its own
/// listing before it opens the editor.
#[derive(Default)]
struct StartParts {
    preset: Option<EditorStart>,
    global: Option<PendingEditor>,
    prompt: Option<(SystemPromptEditorStart, SystemPromptSaved)>,
    theme: Option<(ThemeEditorStart, Arrival)>,
    card: Option<(CardStart, Arrival)>,
    new_macro: bool,
    world_book: Option<(Uuid, Option<usize>)>,
}

impl From<LibraryStart> for StartParts {
    fn from(start: LibraryStart) -> Self {
        let none = Self::default();
        match start {
            LibraryStart::Browse => none,
            LibraryStart::Preset(start) => Self {
                preset: Some(start),
                ..none
            },
            LibraryStart::GlobalPreset(pending) => Self {
                global: Some(pending),
                ..none
            },
            LibraryStart::Prompt(start, on_saved) => Self {
                prompt: Some((start, on_saved)),
                ..none
            },
            LibraryStart::Theme(start, arrival) => Self {
                theme: Some((start, arrival)),
                ..none
            },
            LibraryStart::Card(start, arrival) => Self {
                card: Some((start, arrival)),
                ..none
            },
            LibraryStart::NewMacro => Self {
                new_macro: true,
                ..none
            },
            LibraryStart::WorldBook { id, entry } => Self {
                world_book: Some((id, entry)),
                ..none
            },
        }
    }
}

/// The character or persona editor that a Library opened from outside starts on.
pub(super) enum CardStart {
    EditCharacter(CharacterId),
    NewCharacter,
    EditPersona(PersonaId),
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
    /// The Library, while it is open.
    pub fn library(&self) -> Option<&Entity<Library>> {
        self.library.as_ref()
    }

    /// Whether the Library has its dialog, which a start that reads first opens only once it has
    /// the editor to show.
    #[doc(hidden)]
    pub fn library_shown(&self) -> bool {
        matches!(self.library_dialog, Some(LibraryDialog::Open(_)))
    }

    /// Opens the Library straight at a sampling preset editor, so that finishing there returns
    /// to where the user was.
    pub(super) fn open_preset_editor(
        &mut self,
        start: EditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.library.clone() {
            Some(library) => library.update(cx, |library, cx| {
                library.edit_preset_from_outside(start, window, cx);
            }),
            None => self.open_library_editing(LibraryStart::Preset(start), window, cx),
        }
    }

    /// Opens the Library straight at the editor of the stored character `id`, so that finishing
    /// there returns to where the user was. The Character chip's Edit and the Cast menu's use it.
    pub(super) fn open_character_editor(
        &mut self,
        id: CharacterId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.library.clone() {
            Some(library) => self.edit_character(&library, id, Arrival::Outside, cx),
            None => {
                let start = LibraryStart::Card(CardStart::EditCharacter(id), Arrival::Outside);
                self.open_library_editing(start, window, cx);
            }
        }
    }

    /// Opens the Library straight at the editor of a new, unsaved character.
    pub(super) fn open_new_character_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.library.clone() {
            Some(library) => library.update(cx, |library, cx| {
                library.open_new_character(Arrival::Outside, window, cx);
            }),
            None => {
                let start = LibraryStart::Card(CardStart::NewCharacter, Arrival::Outside);
                self.open_library_editing(start, window, cx);
            }
        }
    }

    /// Closes the Library at its own request, and not a dialog opened over it since. Closing the
    /// dialog this way runs none of its close handlers.
    fn close_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(LibraryDialog::Open(dialog)) = self.library_dialog {
            window.close_dialog_by_id(dialog, cx);
            self.library_closed(window, cx);
        }
    }

    /// Whether `library`, which asked for something, is still the one that is open.
    pub(super) fn shows_library(&self, library: &Entity<Library>) -> bool {
        self.library.as_ref() == Some(library)
    }

    /// Lets the view of a Library go that is no longer on screen, with what would open in it next.
    pub(super) fn put_library_away(&mut self, cx: &mut Context<Self>) {
        self.work.forget_what_opens_next();
        if let Some(library) = self.library.take() {
            library.update(cx, |library, cx| library.put_away(cx));
        }
        self.library_dialog = None;
        self._library_subscription = None;
    }

    /// Lets the view of the closed Library go and shows what it may have changed. A wizard it
    /// covered starts its step anew, as what had the focus there may be gone.
    fn library_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.put_library_away(cx);
        self.preset_for_wizard = None;
        self.world_book_for_chat = None;
        self.publish_prompt_chip(cx);
        self.chat.update(cx, |chat, cx| chat.relist_macros(cx));
        self.end_theme_preview(window, cx);
        if let Some(wizard) = self.new_chat_wizard() {
            window.focus(&wizard.read(cx).step_focus(cx), cx);
        }
    }

    pub(super) fn open_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library_editing(LibraryStart::Browse, window, cx);
    }

    /// Opens the Library directly at a system prompt draft. Every save passes the
    /// stored UUID to `on_saved`, with the editor still open when the form changed meanwhile.
    /// Cancelling drops the callback. An open Library takes the editor in place when it is free
    /// to, and a toast says why when it is not.
    pub fn open_system_prompt_editor(
        &mut self,
        start: SystemPromptEditorStart,
        on_saved: SystemPromptSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.library.clone() {
            Some(library) => {
                let opened = library.update(cx, |library, cx| {
                    library.edit_system_prompt_from_outside(start, on_saved, window, cx)
                });
                if let Err(refused) = opened {
                    system_prompts::prompt_editor_refused(refused, window, cx);
                }
            }
            None => self.open_library_editing(LibraryStart::Prompt(start, on_saved), window, cx),
        }
    }

    /// Opens the Library at `start` as [`Self::open_library_editing`] does, in place of Settings.
    pub(super) fn open_library_for_settings(
        &mut self,
        start: LibraryStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        let returns_focus = self.focus_or_composer(window, cx);
        self.open_library_returning_to(returns_focus, start, window, cx);
    }

    /// Opens the Library at `start`, over the chat or over another dialog.
    pub(super) fn open_library_editing(
        &mut self,
        start: LibraryStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let returns_focus = self.focus_after_modal(window, cx);
        self.open_library_returning_to(returns_focus, start, window, cx);
    }

    /// Opens the Library at the editor `start` asks for, or at its default section for a plain
    /// browse, and gives the focus to `returns_focus` once it closes. Its first frame is always
    /// final: a start whose editor needs a read (a stored object, or a listing) builds the
    /// Library without a dialog and shows it once the read has opened the editor, so no other
    /// section is painted meanwhile. The other starts open their editor before the dialog opens.
    /// Why not open at the section with a loading line: the editor would then replace that line
    /// a frame or two later, which is the flash again.
    fn open_library_returning_to(
        &mut self,
        returns_focus: FocusHandle,
        start: LibraryStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.library.is_some() {
            return;
        }
        if self.session.open.is_none() {
            return;
        }
        self.chat
            .update(cx, |chat, cx| chat.abandon_composer_edit(window, cx));
        let reads = start.reads_before_opening();
        let operations = self.data_operations.clone();
        let settings = self.settings.clone();
        let library = cx.new(|cx| Library::new(operations, settings, window, cx));
        self._library_subscription = Some(cx.subscribe_in(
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
                LibraryEvent::Close => view.close_library(window, cx),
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
        ));
        let StartParts {
            preset,
            global,
            prompt,
            theme,
            card,
            new_macro,
            world_book,
        } = StartParts::from(start);
        self.library = Some(library.clone());
        self.library_dialog = Some(LibraryDialog::Awaited { returns_focus });
        let listed_for_preset = match preset {
            Some(start @ EditorStart::Unsaved(_)) => {
                library.update(cx, |library, cx| {
                    library.edit_preset_from_outside(start, window, cx);
                });
                None
            }
            stored => stored,
        };
        self.show_library_presets(&library, listed_for_preset, cx);
        self.pending_global_editor = global;
        self.show_library_global_presets(&library, cx);
        let listed_for_prompt = match prompt {
            Some((SystemPromptEditorStart::New, on_saved)) => {
                let opened = library.update(cx, |library, cx| {
                    library.edit_system_prompt_from_outside(
                        SystemPromptEditorStart::New,
                        on_saved,
                        window,
                        cx,
                    )
                });
                if let Err(refused) = opened {
                    system_prompts::prompt_editor_refused(refused, window, cx);
                }
                None
            }
            listed => listed,
        };
        self.show_library_system_prompts(&library, listed_for_prompt, cx);
        self.show_library_regex_rules(&library, cx);
        self.show_library_macros(&library, cx);
        if new_macro {
            library.update(cx, |library, cx| {
                library.new_macro(Arrival::Outside, window, cx);
            });
        }
        self.show_library_world_books(&library, cx);
        self.show_library_themes(&library, cx);
        if let Some((start, arrival)) = theme {
            library.update(cx, |library, cx| {
                library.edit_theme_from_outside(start, arrival, window, cx);
            });
        }
        if let Some((id, entry)) = world_book {
            self.edit_world_book(&library, id, entry, Arrival::Outside, cx);
        }
        match card {
            Some((CardStart::EditCharacter(id), arrival)) => {
                self.edit_character(&library, id, arrival, cx);
            }
            Some((CardStart::NewCharacter, arrival)) => library.update(cx, |library, cx| {
                library.open_new_character(arrival, window, cx);
            }),
            Some((CardStart::EditPersona(id), arrival)) => {
                self.edit_persona(&library, id, arrival, cx);
            }
            None => {}
        }
        self.reload_library_entries(cx);
        if !reads {
            self.reveal_library(&library, window, cx);
        }
    }

    /// Opens the Library's dialog if it has none yet. The focus goes to the editor the start
    /// opened, or else to the filter.
    pub(super) fn reveal_library(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.shows_library(library) {
            return;
        }
        let Some(LibraryDialog::Awaited { returns_focus }) = &self.library_dialog else {
            return;
        };
        let focused = window.focused(cx);
        window.focus(returns_focus, cx);
        let content = library.clone();
        let leaving = library.downgrade();
        let this = cx.weak_entity();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let closed = this.clone();
            let leaving = leaving.clone();
            modal_frame(dialog, DIALOG_MINIMUM_SIZE, content.clone(), window, cx)
                .on_cancel(move |_, window, cx| {
                    leaving
                        .update(cx, |library, cx| library.dismissed(window, cx))
                        .unwrap_or(true)
                })
                .on_close(move |_, window, cx| {
                    closed
                        .update(cx, |view, cx| view.library_closed(window, cx))
                        .ok();
                })
        });
        self.library_dialog = Some(LibraryDialog::Open(dialog));
        match focused.filter(|_| library.read(cx).holds_editor_or_import()) {
            Some(editing) => window.focus(&editing, cx),
            None => window.focus(&library.read(cx).filter_focus(cx), cx),
        }
    }

    /// Drops a Library that was never shown, because the read its editor waited for failed.
    pub(super) fn abandon_hidden_library(&mut self, library: &Entity<Library>) {
        if self.shows_library(library)
            && matches!(self.library_dialog, Some(LibraryDialog::Awaited { .. }))
        {
            self.library_dialog = None;
            self.library = None;
            self._library_subscription = None;
            self.preset_for_wizard = None;
            self.world_book_for_chat = None;
        }
    }

    /// Reads the characters and personas that the open Library and the wizard list, off the
    /// foreground thread.
    pub(super) fn reload_library_entries(&mut self, cx: &mut Context<Self>) {
        if self.library.is_none() && self.new_chat.is_none() || self.session.open.is_none() {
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
                if let Some(library) = &view.library {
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
        let library = self.library.clone();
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
