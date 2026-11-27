//! Opening the Library, and the database work behind what it asks for.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use adamantine_app::characters::{self, PictureError};
use adamantine_app::data_dir::Database;
use adamantine_app::sessions_store::SessionStoreError;
use adamantine_core::crypto::DerivedKey;
use gpui::{Context, Entity, Image, ImageFormat, PathPromptOptions, Task, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogEntrance;

use super::AppView;
use crate::library::{DIALOG_WIDTH, Kind, Library, LibraryEvent, PictureRequest, PictureTarget};
use crate::tokio_bridge;

/// Where a worker thread opens its own connection, with the key of an encrypted directory.
type DatabaseLocation = (PathBuf, Option<DerivedKey>);

/// A picture as stored after a change, with a character picture's new content key.
struct StoredPicture {
    key: Option<String>,
    png: Option<Vec<u8>>,
}

fn read_picture(
    db: &Database,
    request: &PictureRequest,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    let slug = &request.target.slug;
    match (request.target.kind, &request.key) {
        (Kind::Character, Some(key)) => characters::character_picture_for_key(db, slug, key),
        (Kind::Character, None) => Ok(None),
        (Kind::Persona, _) => characters::persona_picture(db, slug),
    }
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
    let bytes = std::fs::read(file).map_err(|error| format!("Could not read {name}: {error}"))?;
    let failed = |error: &dyn std::fmt::Display| format!("Could not use {name}: {error}");
    let db = Database::open(&path, key.as_ref()).map_err(|error| failed(&error))?;
    let slug = &target.slug;
    match target.kind {
        Kind::Character => characters::set_character_picture(&db, slug, &bytes),
        Kind::Persona => characters::set_persona_picture(&db, slug, &bytes),
    }
    .map_err(|error| match error {
        PictureError::Decode { .. } => {
            format!("Could not use {name}: {error}. Choose a PNG, JPEG, or WebP picture.")
        }
        error => failed(&error),
    })?;
    let stored = match target.kind {
        Kind::Character => characters::character_picture_key(&db, slug).and_then(|key| {
            Ok(StoredPicture {
                png: characters::character_picture(&db, slug)?,
                key,
            })
        }),
        Kind::Persona => {
            characters::persona_picture(&db, slug).map(|png| StoredPicture { key: None, png })
        }
    };
    stored.map_err(|error| format!("{name} was stored but could not be shown: {error}"))
}

impl AppView {
    /// The Library, while it is open.
    pub fn library(&self) -> Option<&Entity<Library>> {
        self.library.as_ref()
    }

    fn database_location(&self) -> Option<DatabaseLocation> {
        let directory = self.session.directory.as_ref()?;
        let key = self.session.keys.as_ref().map(|keys| keys.db_key().clone());
        Some((directory.database_path(), key))
    }

    pub(super) fn open_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.is_some() {
            return;
        }
        let Some((path, key)) = self.database_location() else {
            return;
        };
        let listing = tokio_bridge::spawn_blocking(cx, move || {
            let db = Database::open_for_reading(&path, key.as_ref())?;
            characters::list_library(&db)
        });

        let library = cx.new(|cx| Library::new(window, cx));
        self._library_subscription = Some(cx.subscribe(
            &library,
            |view, library, event: &LibraryEvent, cx| match event {
                LibraryEvent::LoadPictures(requests) => {
                    view.load_library_pictures(&library, requests.clone(), cx)
                        .detach();
                }
                LibraryEvent::ChangePicture(target) => {
                    view.change_picture(target.clone(), cx).detach();
                }
            },
        ));
        let content = library.clone();
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = content.clone();
            let closed = this.clone();
            dialog
                .w(DIALOG_WIDTH)
                .p(px(0.))
                .centered()
                .entrance(DialogEntrance::None)
                .overlay_closable(false)
                .close_button(false)
                // Enter activates the focused control and never closes the Library.
                .on_ok(|_, _, _| false)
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
        let loading = library.downgrade();
        self.library = Some(library);
        cx.spawn(async move |_, cx| {
            let entries = match listing.await {
                Ok(listed) => listed.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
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

    /// Reads the requested pictures off the foreground. One that cannot be read is logged and
    /// leaves its monogram.
    fn load_library_pictures(
        &self,
        library: &Entity<Library>,
        requests: Vec<PictureRequest>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let Some((path, key)) = self.database_location() else {
            return Task::ready(());
        };
        let reading = tokio_bridge::spawn_blocking(cx, move || {
            let db = Database::open_for_reading(&path, key.as_ref())?;
            Ok::<_, SessionStoreError>(
                requests
                    .into_iter()
                    .map(|request| {
                        let png = read_picture(&db, &request);
                        (request, png)
                    })
                    .collect::<Vec<_>>(),
            )
        });
        let library = library.downgrade();
        cx.spawn(async move |this, cx| {
            let read = match reading.await {
                Ok(Ok(read)) => read,
                Ok(Err(error)) => {
                    tracing::warn!(error = %error, "app_view.library_pictures");
                    return;
                }
                Err(error) => {
                    tracing::warn!(error = %error, "app_view.library_pictures");
                    return;
                }
            };
            this.update(cx, |view, cx| {
                for (request, png) in read {
                    let picture = view.shared_picture(request.key.as_deref(), || png);
                    library
                        .update(cx, |library, cx| {
                            library.show_loaded_picture(request.target, picture, cx);
                        })
                        .ok();
                }
            })
            .ok();
        })
    }

    /// The image of stored PNG bytes. A picture with a content key is shared with every view
    /// that shows it.
    fn shared_picture(
        &mut self,
        key: Option<&str>,
        png: impl FnOnce() -> Result<Option<Vec<u8>>, SessionStoreError>,
    ) -> Option<Arc<Image>> {
        match key {
            Some(key) => self.portraits.get_or_load(key, png),
            None => match png() {
                Ok(png) => png.map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png))),
                Err(error) => {
                    tracing::warn!(error = %error, "portrait.picture_unreadable");
                    None
                }
            },
        }
    }

    /// Asks for a picture file with the platform's dialog, which cannot filter by type, so the
    /// application crate decides which files it accepts.
    fn change_picture(&mut self, target: PictureTarget, cx: &mut Context<Self>) -> Task<()> {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Change picture".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match chosen.await {
                Ok(chosen) => chosen.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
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
                                .map_err(|error| error.to_string())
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
            this.update(cx, |view, cx| {
                view.finish_picture_change(target, outcome, cx)
            })
            .ok();
        })
    }

    /// Shows the outcome of a picture change: `None` when the user chose no file. A failure
    /// whose Library has been closed is shown in the chat.
    fn finish_picture_change(
        &mut self,
        target: PictureTarget,
        outcome: Result<Option<StoredPicture>, String>,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.clone();
        match outcome {
            Ok(Some(StoredPicture { key, png })) => {
                let picture = self.shared_picture(key.as_deref(), || Ok(png));
                if let Some(library) = library {
                    library.update(cx, |library, cx| {
                        library.show_changed_picture(target, picture, cx);
                    });
                }
                if let Some(sessions) = self.list_sessions(cx) {
                    self.show_in_sidebar(sessions, cx);
                }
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
                    None => self
                        .chat
                        .update(cx, |chat, cx| chat.show_error(message, cx)),
                }
            }
        }
    }
}
