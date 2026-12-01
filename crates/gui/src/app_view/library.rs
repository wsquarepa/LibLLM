//! Opening the Library, and the database work behind what it asks for.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use adamantine_app::characters::{self, PictureError};
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Image, PathPromptOptions, Task, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogEntrance;

use super::settings::ReturnFocus;
use super::{AppView, feedback};
use crate::library::{
    Arrival, CardGridHost, CardKind, DIALOG_WIDTH, EditorStart, Library, LibraryEvent,
    PictureRequest, PictureTarget,
};
use crate::tokio_bridge;

fn show_loaded_picture<H: CardGridHost>(
    host: &mut H,
    target: PictureTarget,
    picture: Option<Arc<Image>>,
    cx: &mut Context<H>,
) {
    if host.card_grid_mut().show_loaded_picture(target, picture) {
        cx.notify();
    }
}

/// Where a worker thread opens its own connection, with the key of an encrypted directory.
type DatabaseLocation = (PathBuf, Option<DerivedKey>);

/// A picture as stored after a change, with its new content key.
struct StoredPicture {
    key: Option<String>,
    png: Option<Vec<u8>>,
}

fn read_picture(
    db: &Database,
    request: &PictureRequest,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    let PictureRequest { target, key } = request;
    match target.kind {
        CardKind::Character => characters::character_picture_for_key(db, &target.slug, key),
        CardKind::Persona => characters::persona_picture_for_key(db, &target.slug, key),
    }
}

fn read_stored(
    db: &Database,
    PictureTarget { kind, slug }: &PictureTarget,
) -> Result<StoredPicture, SessionStoreError> {
    let (key, png) = match kind {
        CardKind::Character => (
            characters::character_picture_key(db, slug)?,
            characters::character_picture(db, slug)?,
        ),
        CardKind::Persona => (
            characters::persona_picture_key(db, slug)?,
            characters::persona_picture(db, slug)?,
        ),
    };
    Ok(StoredPicture { key, png })
}

/// Stores the picture in `file` for `target` and reads it back. The error is the text the
/// detail panel shows, which names the file.
fn replace_picture(
    (path, key): DatabaseLocation,
    target: &PictureTarget,
    file: &Path,
) -> Result<StoredPicture, String> {
    let name = file.file_name().map_or_else(
        || file.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let bytes = std::fs::read(file)
        .map_err(|error| format!("Could not read {name}: {}", error_chain(&error)))?;
    let failed = |reason: String| format!("Could not use {name}: {reason}");
    let db = Database::open(&path, key.as_ref()).map_err(|error| failed(error_chain(&error)))?;
    let slug = &target.slug;
    match target.kind {
        CardKind::Character => characters::set_character_picture(&db, slug, &bytes),
        CardKind::Persona => characters::set_persona_picture(&db, slug, &bytes),
    }
    .map_err(|error| {
        // The text shown leaves out the detected format and the decoder's own error.
        tracing::warn!(slug = %slug, error = ?error, "app_view.picture_rejected");
        match error {
            PictureError::UnsupportedFormat { .. } => format!("{}.", failed(error.to_string())),
            PictureError::Decode { .. } => {
                format!(
                    "{}. Choose a PNG, JPEG, or WebP picture.",
                    failed(error.to_string())
                )
            }
            error => failed(error_chain(&error)),
        }
    })?;
    read_stored(&db, target).map_err(|error| {
        format!(
            "{name} was stored but could not be shown: {}",
            error_chain(&error)
        )
    })
}

impl AppView {
    /// The Library, while it is open.
    pub fn library(&self) -> Option<&Entity<Library>> {
        self.library.as_ref()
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
            None => self.open_library_editing(Some(start), window, cx),
        }
    }

    /// Closes the Library at its own request. Closing the dialog this way runs none of its
    /// close handlers, so the view is let go here.
    fn close_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.take().is_some() {
            self._library_subscription = None;
            window.close_dialog(cx);
        }
    }

    pub(super) fn database_location(&self) -> Option<DatabaseLocation> {
        let directory = self.session.directory()?;
        let key = self.keys().map(|keys| keys.db_key().clone());
        Some((directory.database_path(), key))
    }

    pub(super) fn open_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_library_editing(None, window, cx);
    }

    /// Opens the Library, and the editor on `edit` once the sampling presets are listed.
    fn open_library_editing(
        &mut self,
        edit: Option<EditorStart>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.library.is_some() {
            return;
        }
        if self.database_location().is_none() {
            return;
        }
        let operations = self.data_operations.clone();
        let library = cx.new(|cx| Library::new(operations, window, cx));
        self._library_subscription = Some(cx.subscribe_in(
            &library,
            window,
            |view, library, event: &LibraryEvent, window, cx| match event {
                LibraryEvent::LoadPictures(requests) => {
                    view.load_card_pictures(library, requests.clone(), cx)
                        .detach();
                }
                LibraryEvent::ChangePicture(target) => {
                    view.change_picture(target.clone(), window, cx).detach();
                }
                LibraryEvent::SamplingPreset(request) => {
                    view.library_preset_request(library, request, window, cx);
                }
                LibraryEvent::Close => view.close_library(window, cx),
                LibraryEvent::CloseWindow(target) => view.close_window(*target, window, cx),
                // Only the Settings button of a toast can ask while the Library is open.
                LibraryEvent::OpenSettings(section) => {
                    view.open_settings(*section, ReturnFocus::Gear, window, cx);
                }
                LibraryEvent::ImportFiles(paths) => {
                    view.import_files(paths.clone(), None, Arrival::FromList, window, cx);
                }
                LibraryEvent::ChooseImportFiles(kind) => {
                    view.choose_import_files(*kind, window, cx);
                }
            },
        ));
        let content = library.clone();
        let leaving = library.downgrade();
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = content.clone();
            let closed = this.clone();
            let leaving = leaving.clone();
            dialog
                .w(DIALOG_WIDTH)
                .p(px(0.))
                .centered()
                .entrance(DialogEntrance::None)
                .overlay_closable(false)
                .close_button(false)
                // Enter activates the focused control and never closes the Library.
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, window, cx| {
                    leaving
                        .update(cx, |library, cx| library.dismissed(window, cx))
                        .unwrap_or(true)
                })
                .content(move |body, _, _| body.child(content.clone()))
                .on_close(move |_, _, cx| {
                    closed
                        .update(cx, |view, _| {
                            view.library = None;
                            view._library_subscription = None;
                        })
                        .ok();
                })
        });
        window.focus(&library.read(cx).filter_focus(cx), cx);
        self.show_library_presets(&library, edit, window, cx);
        self.reload_library_entries(&library, cx);
        self.library = Some(library);
    }

    /// Reads the characters and personas the Library lists, off the foreground thread.
    pub(super) fn reload_library_entries(&self, library: &Entity<Library>, cx: &mut Context<Self>) {
        let Some((path, key)) = self.database_location() else {
            return;
        };
        let listing = tokio_bridge::spawn_blocking(cx, move || {
            let db = Database::open_for_reading(&path, key.as_ref())?;
            characters::list_library(&db)
        });
        let loading = library.downgrade();
        cx.spawn(async move |_, cx| {
            let entries = match listing.await {
                Ok(listed) => listed.map_err(|error| error_chain(&error)),
                Err(error) => Err(error_chain(&error)),
            };
            if let Err(error) = &entries {
                tracing::error!(error = %error, "app_view.library_list");
            }
            loading
                .update(cx, |library, cx| library.load(entries, cx))
                .ok();
        })
        .detach();
    }

    /// Shows the requested pictures that another view already holds, and reads the others off
    /// the foreground. One that cannot be read is logged and leaves its monogram.
    pub(super) fn load_card_pictures<H: CardGridHost>(
        &mut self,
        host: &Entity<H>,
        requests: Vec<PictureRequest>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let mut unread = Vec::new();
        for request in requests {
            match self.portraits.get(&request.key) {
                Some(picture) => host.update(cx, |host, cx| {
                    show_loaded_picture(host, request.target, Some(picture), cx);
                }),
                None => unread.push(request),
            }
        }
        if unread.is_empty() {
            return Task::ready(());
        }
        let Some((path, key)) = self.database_location() else {
            return Task::ready(());
        };
        let reading = tokio_bridge::spawn_blocking(cx, move || {
            let db = Database::open_for_reading(&path, key.as_ref())?;
            Ok::<_, SessionStoreError>(
                unread
                    .into_iter()
                    .map(|request| {
                        let png = read_picture(&db, &request);
                        (request, png)
                    })
                    .collect::<Vec<_>>(),
            )
        });
        let host = host.downgrade();
        cx.spawn(async move |this, cx| {
            let read = match reading.await {
                Ok(Ok(read)) => read,
                Ok(Err(error)) => {
                    tracing::warn!(error = %error_chain(&error), "app_view.library_pictures");
                    return;
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(&error), "app_view.library_pictures");
                    return;
                }
            };
            this.update(cx, |view, cx| {
                for (request, png) in read {
                    let picture = view.portraits.get_or_load(&request.key, || png);
                    host.update(cx, |host, cx| {
                        show_loaded_picture(host, request.target, picture, cx);
                    })
                    .ok();
                }
            })
            .ok();
        })
    }

    /// Asks for a picture file with the platform's dialog, which cannot filter by type, so the
    /// application crate decides which files it accepts.
    fn change_picture(
        &mut self,
        target: PictureTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Change picture".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match chosen.await {
                Ok(chosen) => chosen.map_err(|error| format!("{error:#}")),
                Err(error) => Err(error_chain(&error)),
            };
            let outcome = match chosen {
                Ok(paths) => match paths.and_then(|paths| paths.into_iter().next()) {
                    Some(file) => {
                        // The directory is looked up now, as its key may have changed while
                        // the file dialog was open.
                        let storing = this.update(cx, |view, cx| {
                            let location = view.database_location()?;
                            let target = target.clone();
                            Some(tokio_bridge::spawn_blocking(cx, move || {
                                replace_picture(location, &target, &file)
                            }))
                        });
                        match storing {
                            Ok(Some(storing)) => storing
                                .await
                                .map_err(|error| error_chain(&error))
                                .and_then(|stored| stored)
                                .map(Some),
                            Ok(None) => Err("The data directory is not open.".to_owned()),
                            Err(_) => return,
                        }
                    }
                    None => Ok(None),
                },
                Err(error) => Err(format!("The file dialog could not be opened: {error}")),
            };
            this.update_in(cx, |view, window, cx| {
                view.finish_picture_change(target, outcome, window, cx)
            })
            .ok();
        })
    }

    /// Shows the outcome of a picture change: `None` when the user chose no file. A failure
    /// whose Library has been closed is a toast.
    fn finish_picture_change(
        &mut self,
        target: PictureTarget,
        outcome: Result<Option<StoredPicture>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.clone();
        match outcome {
            Ok(Some(StoredPicture { key, png })) => {
                let picture = key.and_then(|key| self.portraits.get_or_load(&key, || Ok(png)));
                if let Some(library) = library {
                    library.update(cx, |library, cx| {
                        library.show_changed_picture(target, picture, cx);
                    });
                }
                if let Some(sessions) = self.list_sessions(cx) {
                    self.show_in_sidebar(sessions, cx);
                }
                self.publish_roles(cx);
            }
            Ok(None) => {
                if let Some(library) = library {
                    library.update(cx, |library, cx| library.cancel_picture_change(cx));
                }
            }
            Err(message) => {
                tracing::warn!(
                    slug = %target.slug,
                    error = %message,
                    "app_view.change_picture"
                );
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
