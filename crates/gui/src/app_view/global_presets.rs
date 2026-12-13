//! The database work behind the Library's instruct, context and reasoning presets, and the way
//! into their editor from Settings › Generation. A change is stored, then the kind is listed
//! again for the Library and the preset library turns are built from is read again, so the next
//! turn and Settings use it.

use std::sync::Arc;

use adamantine_app::preset_store::{
    self, PresetDeleteError, PresetEntry, PresetRestoreError, SettingsDefault,
};
use adamantine_app::presets::PresetLibrary;
use adamantine_core::preset::PresetKind;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::export::report_export_failure;
use super::library::LibraryStart;
use super::library::refusal;
use super::work::{Exported, Read};
use super::{AppView, feedback};
use crate::confirm;
use crate::library::{
    Arrival, EditorId, EditorRefused, GlobalDraft, GlobalPresetChange, Library, LibraryPreset,
};
use crate::settings_modal::Section;

const PRESET_EXPORT_FAILED: &str = "Could not export the preset";
const PRESET_NOT_RESTORED: &str = "Could not restore the preset";
const BUILT_INS_NOT_RESTORED: &str = "Could not restore the built-in presets";
const EDITOR_NOT_OPENED: &str = "Could not open the preset editor";
const PRESETS_UNREAD: &str = "The presets are still being read. Try again in a moment.";

/// The editor the Library opens once the presets of its kind are listed.
pub(super) struct PendingEditor {
    kind: PresetKind,
    open: fn(&mut Library, Uuid, Arrival, &mut Window, &mut Context<Library>) -> EditResult,
    id: Uuid,
    arrival: Arrival,
}

type EditResult = Result<(), EditorRefused>;

impl PendingEditor {
    /// The editor of preset `id` of kind `T`, reached by `arrival`.
    pub(super) fn new<T: LibraryPreset>(id: Uuid, arrival: Arrival) -> Self {
        Self {
            kind: T::KIND,
            open: Library::edit_global_from_outside::<T>,
            id,
            arrival,
        }
    }
}

/// The presets of kind `T` as the Library lists them, or why they could not be listed.
type Listed<T> = Result<Vec<PresetEntry<T>>, DbError>;

/// What a change hands back: its own outcome, the kind listed again, and the preset library
/// read again.
struct Changed<R, T> {
    outcome: R,
    listed: Listed<T>,
    presets: Result<PresetLibrary, DbError>,
}

/// What came of restoring a built-in that the database could be asked about.
enum Restore<T> {
    Restored(Box<Changed<(), T>>),
    /// Why the preset was left as it is: it is not an edited built-in, or its bundled name is
    /// taken.
    Refused(String),
}

fn list<T: LibraryPreset>(db: &Database) -> Listed<T> {
    preset_store::list(db).inspect_err(|error| {
        tracing::error!(kind = T::KIND.as_str(), error = %error_chain(error), "app_view.list_presets");
    })
}

/// `outcome` with the kind and the preset library as `db` now holds them.
fn changed<R, T: LibraryPreset>(db: &Database, outcome: R) -> Changed<R, T> {
    Changed {
        outcome,
        listed: list(db),
        presets: PresetLibrary::load(db),
    }
}

/// Logs that `operation` failed on a preset of kind `T`.
fn log_failure<T: LibraryPreset>(operation: &'static str, error: &anyhow::Error) {
    tracing::warn!(
        kind = T::KIND.as_str(),
        operation,
        error = %error_chain(error.as_ref()),
        "app_view.preset_failed"
    );
}

/// Logs that `operation` failed on a preset of kind `T` and says so in a notification titled
/// `title`.
fn report_failure<T: LibraryPreset>(
    operation: &'static str,
    title: &'static str,
    error: &anyhow::Error,
    window: &mut Window,
    cx: &mut Context<AppView>,
) {
    log_failure::<T>(operation, error);
    feedback::failure(title, format!("{error:#}"), window, cx);
}

/// What a delete confirmation says: the preset, and, for the one Settings uses, the preset that
/// takes its place.
fn deletion_consequence(kind: PresetKind, name: &str, fallback: Option<&str>) -> String {
    let fallback = fallback.map_or_else(String::new, |fallback| {
        format!(" It is the default in Settings; the default becomes \u{201c}{fallback}\u{201d}.")
    });
    format!("Delete the {kind} preset \u{201c}{name}\u{201d}?{fallback} This cannot be undone.")
}

/// What a restore confirmation says: the preset, the `bundled` name it takes back when it was
/// renamed, and that the edits made to it are lost.
fn restoration_consequence(kind: PresetKind, name: &str, bundled: &str) -> String {
    let bundled_name = if name == bundled {
        "name".to_owned()
    } else {
        format!("name, \u{201c}{bundled}\u{201d},")
    };
    format!(
        "Reset the {kind} preset \u{201c}{name}\u{201d} to its bundled {bundled_name} and \
         content? Your changes to it are lost. This cannot be undone."
    )
}

impl AppView {
    /// Lists the presets of every kind in the Library, read off the foreground. The listing of the
    /// kind `pending_global_editor` is of then opens that editor.
    pub(super) fn show_library_global_presets(
        &mut self,
        library: &Entity<Library>,
        cx: &mut Context<Self>,
    ) {
        self.list_global_presets::<InstructPreset>(library, cx);
        self.list_global_presets::<ContextPreset>(library, cx);
        self.list_global_presets::<ReasoningPreset>(library, cx);
    }

    fn list_global_presets<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        cx: &mut Context<Self>,
    ) {
        let library = library.downgrade();
        self.read(
            Read::LibraryGlobalPresets(T::KIND),
            list::<T>,
            move |view, listed, window, cx| {
                if let Some(library) = library.upgrade() {
                    view.show_listed_global_presets(&library, listed, window, cx);
                }
            },
            cx,
        );
    }

    /// Shows `listed` in the Library, then opens the editor the listing was waited for.
    fn show_listed_global_presets<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        listed: anyhow::Result<Vec<PresetEntry<T>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = self
            .pending_global_editor
            .take_if(|editor| editor.kind == T::KIND);
        let waited = pending.is_some();
        let refused = library.update(cx, |library, cx| {
            library.show_global_presets(listed, cx);
            let pending = pending?;
            (pending.open)(library, pending.id, pending.arrival, window, cx).err()
        });
        if let Some(refused) = refused {
            editor_refused(refused, window, cx);
        }
        if waited {
            self.reveal_library(library, window, cx);
        }
    }

    /// Shows what a change left stored: the kind in the Library and the preset library in the
    /// chat and Settings. A preset library that could not be read keeps the one in use.
    fn global_presets_changed<T: LibraryPreset>(
        &mut self,
        listed: Listed<T>,
        presets: Result<PresetLibrary, DbError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A reading of this kind still under way may predate the change. One an editor waits for
        // is made again rather than done without: a change asked for after this one may still be
        // under way.
        self.work.forget_read(&Read::LibraryGlobalPresets(T::KIND));
        if let Some(library) = self.library().cloned() {
            library.update(cx, |library, cx| {
                library.show_global_presets(listed.map_err(Into::into), cx);
            });
            if self
                .pending_global_editor
                .as_ref()
                .is_some_and(|editor| editor.kind == T::KIND)
            {
                self.list_global_presets::<T>(&library, cx);
            }
        }
        match presets {
            Ok(presets) => self.use_presets(Arc::new(presets), window, cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.reload_presets");
            }
        }
    }

    pub(super) fn library_global_preset_request<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        change: &GlobalPresetChange<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            GlobalPresetChange::Save(editor, draft) => {
                self.save_global_preset(library, *editor, draft.clone(), cx);
            }
            GlobalPresetChange::Rename { id, name } => {
                self.rename_global_preset::<T>(library, *id, name.clone(), cx);
            }
            GlobalPresetChange::Duplicate(id) => {
                self.duplicate_global_preset::<T>(library, *id, cx);
            }
            GlobalPresetChange::Delete(id) => {
                self.confirm_global_deletion::<T>(library, *id, window, cx);
            }
            GlobalPresetChange::Restore(id) => {
                self.confirm_global_restore::<T>(library, *id, window, cx);
            }
            GlobalPresetChange::RestoreDeleted => {
                self.restore_deleted_global_presets::<T>(library, cx);
            }
            GlobalPresetChange::Export(id) => self.export_global_preset::<T>(*id, cx),
        }
    }

    fn save_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: GlobalDraft<T>,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let asked = GlobalPresetChange::Save(editor, draft.clone());
        let GlobalDraft { id, preset } = draft.clone();
        self.write(
            asked,
            move |db| {
                let saved = match id {
                    Some(id) => preset_store::save(db, id, &preset).map(|()| id),
                    None => preset_store::create_checked(db, &preset),
                };
                saved.map(|id| changed::<_, T>(db, id))
            },
            move |view, saved, window, cx| match saved {
                Ok(Changed {
                    outcome: id,
                    listed,
                    presets,
                }) => {
                    view.global_presets_changed(listed, presets, window, cx);
                    library.update(cx, |library, cx| {
                        library.saved::<T::Editor>(
                            editor,
                            GlobalDraft {
                                id: Some(id),
                                ..draft
                            },
                            |library, _, cx| library.select_global_preset::<T>(id, cx),
                            window,
                            cx,
                        );
                    });
                }
                Err(error) => {
                    log_failure::<T>("save", &error);
                    library.update(cx, |library, cx| {
                        library.refused(editor, refusal(&error), window, cx);
                    });
                }
            },
            cx,
        );
    }

    fn rename_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let typed = name.clone();
        self.write(
            GlobalPresetChange::<T>::Rename {
                id,
                name: name.clone(),
            },
            move |db| {
                db.rename_preset::<T>(id, &name)
                    .map(|()| changed::<_, T>(db, ()))
            },
            move |view, renamed, window, cx| match renamed {
                Ok(Changed {
                    listed, presets, ..
                }) => {
                    view.global_presets_changed(listed, presets, window, cx);
                    library.update(cx, |library, cx| {
                        library.renamed::<PresetEntry<T>>(id, &typed, window, cx);
                    });
                }
                Err(error) => {
                    log_failure::<T>("rename", &error);
                    library.update(cx, |library, cx| {
                        library.rename_refused::<PresetEntry<T>>(
                            id,
                            &typed,
                            format!("{error:#}"),
                            window,
                            cx,
                        );
                    });
                }
            },
            cx,
        );
    }

    fn duplicate_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.write(
            GlobalPresetChange::<T>::Duplicate(id),
            move |db| preset_store::duplicate::<T>(db, id).map(|copy| changed::<_, T>(db, copy)),
            move |view, duplicated, window, cx| match duplicated {
                Ok(Changed {
                    outcome: copy,
                    listed,
                    presets,
                }) => {
                    view.global_presets_changed(listed, presets, window, cx);
                    library.update(cx, |library, cx| {
                        library.select_global_preset::<T>(copy, cx)
                    });
                }
                Err(error) => {
                    report_failure::<T>(
                        "duplicate",
                        "Could not duplicate the preset",
                        &error,
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Reads the preset, asks where to save it with the platform's dialog, writes its JSON there
    /// and toasts the path. A cancelled dialog does nothing.
    fn export_global_preset<T: LibraryPreset>(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.read(
            Read::Export(Exported::GlobalPreset(id)),
            move |db| preset_store::export::<T>(db, id),
            move |view, exported, window, cx| match exported {
                Ok(export) => view.save_export(export, PRESET_EXPORT_FAILED, None, window, cx),
                Err(error) => report_export_failure(PRESET_EXPORT_FAILED, &error, window, cx),
            },
            cx,
        );
    }

    /// Asks before deleting, naming the preset and, when Settings uses it, the kind's default
    /// that takes its place.
    fn confirm_global_deletion<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((name, fallback)) = library.read(cx).global_preset_deletion::<T>(id, cx) else {
            return;
        };
        let consequence = deletion_consequence(T::KIND, &name, fallback.as_deref());
        let this = cx.weak_entity();
        confirm::destructive(
            "Delete preset",
            consequence,
            "Delete preset",
            window,
            cx,
            move |_, cx| {
                this.update(cx, |view, cx| view.delete_global_preset::<T>(id, cx))
                    .ok();
            },
        );
    }

    fn delete_global_preset<T: LibraryPreset>(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let config_path = self.config_path(cx);
        self.write(
            GlobalPresetChange::<T>::Delete(id),
            move |db| -> Result<_, PresetDeleteError> {
                let settings_default = preset_store::delete::<T>(db, &config_path, id)?;
                let settings = match settings_default {
                    SettingsDefault::Replaced => Some(adamantine_config::load_at(&config_path)),
                    SettingsDefault::Unchanged => None,
                };
                Ok(changed::<_, T>(db, settings))
            },
            move |view, deleted, window, cx| match deleted {
                Ok(Changed {
                    outcome: settings,
                    listed,
                    presets,
                }) => {
                    tracing::info!(kind = T::KIND.as_str(), preset = %id, "app_view.preset_delete");
                    if let Some(settings) = settings {
                        view.settings_read(settings, window, cx);
                    }
                    view.global_presets_changed(listed, presets, window, cx);
                }
                Err(error) => {
                    report_failure::<T>(
                        "delete",
                        "Could not delete the preset",
                        &error,
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Asks before resetting a built-in, which discards the edits made to it.
    fn confirm_global_restore<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = library.read(cx).global_preset_name::<T>(id) else {
            return;
        };
        let bundled = T::built_ins()
            .into_iter()
            .find(|built_in| built_in.id == id)
            .map_or_else(
                || name.clone(),
                |built_in| built_in.preset.name().to_owned(),
            );
        let consequence = restoration_consequence(T::KIND, &name, &bundled);
        let library = library.downgrade();
        let this = cx.weak_entity();
        confirm::destructive(
            "Restore built-in preset",
            consequence,
            "Restore built-in",
            window,
            cx,
            move |_, cx| {
                let Some(library) = library.upgrade() else {
                    return;
                };
                this.update(cx, |view, cx| {
                    view.restore_global_preset::<T>(&library, id, cx)
                })
                .ok();
            },
        );
    }

    fn restore_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.write(
            GlobalPresetChange::<T>::Restore(id),
            move |db| match preset_store::restore::<T>(db, id) {
                Ok(()) => Ok(Restore::Restored(Box::new(changed::<_, T>(db, ())))),
                Err(PresetRestoreError::Database(error)) => Err(error),
                Err(refusal) => Ok(Restore::Refused(refusal.to_string())),
            },
            move |view, restored, window, cx| match restored {
                Ok(Restore::Restored(changed)) => {
                    let Changed { listed, presets, .. } = *changed;
                    tracing::info!(kind = T::KIND.as_str(), preset = %id, "app_view.preset_restore");
                    view.global_presets_changed(listed, presets, window, cx);
                    view.note_restore::<T>(&library, PRESET_NOT_RESTORED, None, window, cx);
                }
                Ok(Restore::Refused(refusal)) => {
                    tracing::warn!(kind = T::KIND.as_str(), preset = %id, "app_view.preset_restore_refused");
                    view.note_restore::<T>(&library, PRESET_NOT_RESTORED, Some(refusal), window, cx);
                }
                Err(error) => report_failure::<T>(
                    "restore",
                    PRESET_NOT_RESTORED,
                    &error,
                    window,
                    cx,
                ),
            },
            cx,
        );
    }

    /// Shows in the list of `library`, which asked, why a restore was refused, or that nothing was,
    /// or says why in a toast titled `title` once that Library has closed.
    fn note_restore<T: LibraryPreset>(
        &self,
        library: &Entity<Library>,
        title: &'static str,
        refused: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match refused {
            Some(reason) if !self.shows_library(library) => {
                feedback::failure(title, reason, window, cx);
            }
            refused => library.update(cx, |library, cx| {
                library.show_global_note::<T>(refused, cx);
            }),
        }
    }

    fn restore_deleted_global_presets<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.write(
            GlobalPresetChange::<T>::RestoreDeleted,
            move |db| {
                preset_store::restore_deleted::<T>(db).map(|outcome| changed::<_, T>(db, outcome))
            },
            move |view, restored, window, cx| match restored {
                Ok(Changed {
                    outcome,
                    listed,
                    presets,
                }) => {
                    tracing::info!(
                        kind = T::KIND.as_str(),
                        restored = outcome.restored.len(),
                        refused = outcome.refused.len(),
                        "app_view.preset_restore_deleted"
                    );
                    view.global_presets_changed(listed, presets, window, cx);
                    let refusals: Vec<String> =
                        outcome.refused.iter().map(ToString::to_string).collect();
                    let refused = (!refusals.is_empty()).then(|| refusals.join(" "));
                    view.note_restore::<T>(&library, BUILT_INS_NOT_RESTORED, refused, window, cx);
                }
                Err(error) => {
                    report_failure::<T>(
                        "restore_deleted",
                        BUILT_INS_NOT_RESTORED,
                        &error,
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Opens the editor of the preset of `kind` Settings uses, in place of Settings, which
    /// finishing the editor opens again.
    pub(super) fn edit_default_preset_of(
        &mut self,
        kind: PresetKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            PresetKind::Instruct => self.edit_default_preset::<InstructPreset>(window, cx),
            PresetKind::Context => self.edit_default_preset::<ContextPreset>(window, cx),
            PresetKind::Reasoning => self.edit_default_preset::<ReasoningPreset>(window, cx),
        }
    }

    /// Opens the editor of the kind `T` preset Settings uses, in place of Settings, which
    /// finishing the editor opens again.
    fn edit_default_preset<T: LibraryPreset>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat_library = match &self.session.library {
            Some(Ok(chat_library)) => chat_library,
            Some(Err(error)) => {
                feedback::failure(EDITOR_NOT_OPENED, error_chain(&**error), window, cx);
                return;
            }
            None => {
                feedback::failure(EDITOR_NOT_OPENED, PRESETS_UNREAD, window, cx);
                return;
            }
        };
        let id = chat_library.presets.chosen_id(T::KIND, self.saved(cx));
        let pending = PendingEditor::new::<T>(id, Arrival::Settings(Section::Generation));
        self.open_library_for_settings(LibraryStart::GlobalPreset(pending), window, cx);
    }
}

/// Says why an editor asked for from outside the Library did not open.
fn editor_refused(refused: EditorRefused, window: &mut Window, cx: &mut Context<AppView>) {
    match refused {
        EditorRefused::Busy => feedback::failure(
            EDITOR_NOT_OPENED,
            "The Library has an editor or an import open.",
            window,
            cx,
        ),
        EditorRefused::NotStored => feedback::failure(
            "The preset cannot be edited",
            "It is locked, or was deleted before its editor could open.",
            window,
            cx,
        ),
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::preset::PresetKind;

    use super::{deletion_consequence, restoration_consequence};

    #[test]
    fn a_restore_confirmation_names_the_bundled_name_only_for_a_renamed_built_in() {
        assert_eq!(
            restoration_consequence(PresetKind::Instruct, "ChatML", "ChatML"),
            "Reset the instruct preset \u{201c}ChatML\u{201d} to its bundled name and content? \
             Your changes to it are lost. This cannot be undone."
        );
        assert_eq!(
            restoration_consequence(PresetKind::Instruct, "Mine", "ChatML"),
            "Reset the instruct preset \u{201c}Mine\u{201d} to its bundled name, \
             \u{201c}ChatML\u{201d}, and content? Your changes to it are lost. This cannot be \
             undone."
        );
    }

    #[test]
    fn a_delete_confirmation_names_the_fallback_only_for_the_settings_default() {
        assert_eq!(
            deletion_consequence(PresetKind::Instruct, "Mine", None),
            "Delete the instruct preset \u{201c}Mine\u{201d}? This cannot be undone."
        );
        assert_eq!(
            deletion_consequence(PresetKind::Instruct, "Mine", Some("Mistral V3-Tekken")),
            "Delete the instruct preset \u{201c}Mine\u{201d}? It is the default in Settings; the \
             default becomes \u{201c}Mistral V3-Tekken\u{201d}. This cannot be undone."
        );
    }
}
