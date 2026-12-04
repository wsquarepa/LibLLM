//! The database work behind the Library's instruct, context and reasoning presets, and the way
//! into their editor from Settings › Generation. A change is stored, then the kind is listed
//! again for the Library and the preset library turns are built from is read again, so the next
//! turn and Settings use it.

use std::sync::Arc;

use adamantine_app::preset_store::{
    self, PresetDeleteError, PresetEntry, PresetRestoreError, SettingsDefault,
};
use adamantine_app::presets::PresetLibrary;
use adamantine_core::config::Config;
use adamantine_core::preset::PresetKind;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Task, Window};
use uuid::Uuid;

use super::export::report_export_failure;
use super::library::LibraryStart;
use super::worker::{DATABASE_CLOSED, WorkSlot, read_database};
use super::{AppView, feedback};
use crate::confirm;
use crate::library::{
    Arrival, EditorRefused, GlobalDraft, GlobalPresetChange, Library, LibraryPreset,
};
use crate::settings_modal::Section;

const PRESET_EXPORT_FAILED: &str = "Could not export the preset";
const EDITOR_NOT_OPENED: &str = "Could not open the preset editor";
const PRESETS_UNREAD: &str = "The presets are still being read. Try again in a moment.";

static GLOBAL_PRESET_WORK: WorkSlot<GlobalPresetWork> = WorkSlot {
    running: |view| &mut view.global_presets.work,
    busy: "Another change to the presets is under way. Try again once it ends.",
};

/// A change to the instruct, context or reasoning presets, or a question about one, with what
/// it was asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum GlobalPresetWork {
    Save(PresetKind, Option<Uuid>),
    Rename(PresetKind, Uuid, String),
    Duplicate(PresetKind, Uuid),
    Delete(PresetKind, Uuid),
    Restore(PresetKind, Uuid),
    RestoreDeleted(PresetKind),
    Export(PresetKind, Uuid),
}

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

    /// Takes the editor out of `pending` when it is one of `kind`, and leaves any other.
    pub(super) fn take_for(pending: &mut Option<Self>, kind: PresetKind) -> Option<Self> {
        pending.take_if(|editor| editor.kind == kind)
    }
}

/// The reading of one kind's presets for the Library, and the editor waiting for it.
#[derive(Default)]
pub(super) struct KindReading {
    /// The latest reading of the kind. Replacing it drops what it would still have shown.
    reading: Option<Task<()>>,
    pending_editor: Option<PendingEditor>,
}

/// The state of the work on the instruct, context and reasoning presets. A change runs one at a
/// time across the kinds; each kind is read, and waited for by its editor, on its own.
#[derive(Default)]
pub(super) struct GlobalPresets {
    work: Option<GlobalPresetWork>,
    instruct: KindReading,
    context: KindReading,
    reasoning: KindReading,
}

impl GlobalPresets {
    fn kind_mut(&mut self, kind: PresetKind) -> &mut KindReading {
        match kind {
            PresetKind::Instruct => &mut self.instruct,
            PresetKind::Context => &mut self.context,
            PresetKind::Reasoning => &mut self.reasoning,
        }
    }

    /// Drops every kind's reading and the editor waiting for it, which a closed database leaves
    /// with nothing to read.
    pub(super) fn forget_readings(&mut self) {
        self.instruct = KindReading::default();
        self.context = KindReading::default();
        self.reasoning = KindReading::default();
    }

    /// Whether a change is under way or any kind is still being read.
    fn busy(&self) -> bool {
        self.work.is_some()
            || [&self.instruct, &self.context, &self.reasoning]
                .iter()
                .any(|kind| kind.reading.is_some())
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

fn list<T: LibraryPreset>(db: &Database, config: &Config) -> Listed<T> {
    preset_store::list(db, config).inspect_err(|error| {
        tracing::error!(kind = T::KIND.as_str(), error = %error_chain(error), "app_view.list_presets");
    })
}

/// `outcome` with the kind and the preset library as `db` now holds them.
fn changed<R, T: LibraryPreset>(db: &Database, config: &Config, outcome: R) -> Changed<R, T> {
    Changed {
        outcome,
        listed: list(db, config),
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
    /// Whether the instruct, context or reasoning presets are still being read or changed.
    #[doc(hidden)]
    pub fn global_presets_busy(&self) -> bool {
        self.global_presets.busy()
    }

    /// Lists the presets of kind `T` in the Library, read off the foreground, then opens the
    /// editor `pending` asks for when it is one of kind `T`; an editor of another kind is left in
    /// `pending` for its own kind's listing. A change that lands first lists them and opens it in
    /// its place.
    pub(super) fn show_library_global_presets<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        pending: &mut Option<PendingEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = PendingEditor::take_for(pending, T::KIND);
        let Some(location) = self.database_location() else {
            library.update(cx, |library, cx| {
                library.show_global_presets::<T>(Err(anyhow::Error::msg(DATABASE_CLOSED)), cx);
            });
            return;
        };
        let config = self.saved_config.clone();
        let reading = read_database(cx, location, move |db| list::<T>(db, &config));
        let library = library.downgrade();
        let task = cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update_in(cx, |view, window, cx| {
                if let Some(library) = library.upgrade() {
                    view.show_listed_global_presets(&library, listed, window, cx);
                }
                view.global_presets.kind_mut(T::KIND).reading = None;
            })
            .ok();
        });
        let kind = self.global_presets.kind_mut(T::KIND);
        kind.pending_editor = pending;
        kind.reading = Some(task);
    }

    /// Shows `listed` in the Library, then opens the editor the listing was waited for.
    fn show_listed_global_presets<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        listed: anyhow::Result<Vec<PresetEntry<T>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = self.global_presets.kind_mut(T::KIND).pending_editor.take();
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
        library: &Entity<Library>,
        listed: Listed<T>,
        presets: Result<PresetLibrary, DbError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A reading of this kind still under way may predate the change.
        self.global_presets.kind_mut(T::KIND).reading = None;
        self.show_listed_global_presets(library, listed.map_err(Into::into), window, cx);
        match presets {
            Ok(presets) => self.use_presets(Arc::new(presets), cx),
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
            GlobalPresetChange::Save(draft) => {
                self.save_global_preset(library, draft.clone(), window, cx);
            }
            GlobalPresetChange::Rename { id, name } => {
                self.rename_global_preset::<T>(library, *id, name.clone(), window, cx);
            }
            GlobalPresetChange::Duplicate(id) => {
                self.duplicate_global_preset::<T>(library, *id, window, cx);
            }
            GlobalPresetChange::Delete(id) => {
                self.confirm_global_deletion::<T>(library, *id, window, cx);
            }
            GlobalPresetChange::Restore(id) => {
                self.confirm_global_restore::<T>(library, *id, window, cx);
            }
            GlobalPresetChange::RestoreDeleted => {
                self.restore_deleted_global_presets::<T>(library, window, cx);
            }
            GlobalPresetChange::Export(id) => self.export_global_preset::<T>(*id, window, cx),
        }
    }

    fn save_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        draft: GlobalDraft<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config = self.saved_config.clone();
        let GlobalDraft { id, preset } = draft;
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::Save(T::KIND, id),
            move |db| {
                let saved = match id {
                    Some(id) => preset_store::save(db, id, &preset).map(|()| id),
                    None => preset_store::create_checked(db, &preset),
                };
                saved.map(|id| changed::<_, T>(db, &config, id))
            },
            move |view, saved, window, cx| match saved {
                Ok(Changed {
                    outcome: id,
                    listed,
                    presets,
                }) => {
                    view.global_presets_changed(&library, listed, presets, window, cx);
                    library.update(cx, |library, cx| {
                        library.global_preset_saved::<T>(id, window, cx);
                    });
                }
                Err(error) => {
                    log_failure::<T>("save", &error);
                    library.update(cx, |library, cx| {
                        library.draft_save_failed(format!("{error:#}"), window, cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    fn rename_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config = self.saved_config.clone();
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::Rename(T::KIND, id, name.clone()),
            move |db| {
                db.rename_preset::<T>(id, &name)
                    .map(|()| changed::<_, T>(db, &config, ()))
            },
            move |view, renamed, window, cx| match renamed {
                Ok(Changed {
                    listed, presets, ..
                }) => {
                    view.global_presets_changed(&library, listed, presets, window, cx);
                    library.update(cx, |library, cx| {
                        library.finish_global_rename::<T>(window, cx);
                        library.select_global_preset::<T>(id, cx);
                    });
                }
                Err(error) => {
                    log_failure::<T>("rename", &error);
                    library.update(cx, |library, cx| {
                        library.fail_global_rename::<T>(format!("{error:#}"), cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    fn duplicate_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config = self.saved_config.clone();
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::Duplicate(T::KIND, id),
            move |db| {
                preset_store::duplicate::<T>(db, id).map(|copy| changed::<_, T>(db, &config, copy))
            },
            move |view, duplicated, window, cx| match duplicated {
                Ok(Changed {
                    outcome: copy,
                    listed,
                    presets,
                }) => {
                    view.global_presets_changed(&library, listed, presets, window, cx);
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
            window,
            cx,
        );
    }

    /// Reads the preset, asks where to save it with the platform's dialog, writes its JSON there
    /// and toasts the path. A cancelled dialog does nothing.
    fn export_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::Export(T::KIND, id),
            move |db| preset_store::export::<T>(db, id),
            move |view, exported, window, cx| match exported {
                Ok(export) => view.save_export(export, PRESET_EXPORT_FAILED, None, window, cx),
                Err(error) => report_export_failure(PRESET_EXPORT_FAILED, &error, window, cx),
            },
            window,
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
        let Some((name, fallback)) = library.read(cx).global_preset_deletion::<T>(id) else {
            return;
        };
        let consequence = deletion_consequence(T::KIND, &name, fallback.as_deref());
        let library = library.downgrade();
        let this = cx.weak_entity();
        confirm::destructive(
            "Delete preset",
            consequence,
            "Delete preset",
            window,
            cx,
            move |window, cx| {
                let Some(library) = library.upgrade() else {
                    return;
                };
                this.update(cx, |view, cx| {
                    view.delete_global_preset::<T>(&library, id, window, cx);
                })
                .ok();
            },
        );
    }

    fn delete_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config_path = adamantine_config::config_path();
        let config = self.saved_config.clone();
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::Delete(T::KIND, id),
            // The listing marks the kind's default as the one in use in place of the deleted
            // preset whether or not the config named it, as the rewrite does.
            move |db| -> Result<_, PresetDeleteError> {
                let settings_default = preset_store::delete::<T>(db, &config_path, id)?;
                Ok(changed::<_, T>(db, &config, settings_default))
            },
            move |view, deleted, window, cx| match deleted {
                Ok(Changed {
                    outcome: settings_default,
                    listed,
                    presets,
                }) => {
                    tracing::info!(kind = T::KIND.as_str(), preset = %id, "app_view.preset_delete");
                    if settings_default == SettingsDefault::Replaced {
                        view.refresh_effective_settings(window, cx);
                    }
                    view.global_presets_changed(&library, listed, presets, window, cx);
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
            window,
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
            move |window, cx| {
                let Some(library) = library.upgrade() else {
                    return;
                };
                this.update(cx, |view, cx| {
                    view.restore_global_preset::<T>(&library, id, window, cx);
                })
                .ok();
            },
        );
    }

    fn restore_global_preset<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config = self.saved_config.clone();
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::Restore(T::KIND, id),
            move |db| match preset_store::restore::<T>(db, id) {
                Ok(()) => Ok(Restore::Restored(Box::new(changed::<_, T>(db, &config, ())))),
                Err(PresetRestoreError::Database(error)) => Err(error),
                Err(refusal) => Ok(Restore::Refused(refusal.to_string())),
            },
            move |view, restored, window, cx| match restored {
                Ok(Restore::Restored(changed)) => {
                    let Changed { listed, presets, .. } = *changed;
                    tracing::info!(kind = T::KIND.as_str(), preset = %id, "app_view.preset_restore");
                    view.global_presets_changed(&library, listed, presets, window, cx);
                    library.update(cx, |library, cx| library.show_global_note::<T>(None, cx));
                }
                Ok(Restore::Refused(refusal)) => {
                    tracing::warn!(kind = T::KIND.as_str(), preset = %id, "app_view.preset_restore_refused");
                    library.update(cx, |library, cx| {
                        library.show_global_note::<T>(Some(refusal), cx);
                    });
                }
                Err(error) => report_failure::<T>(
                    "restore",
                    "Could not restore the preset",
                    &error,
                    window,
                    cx,
                ),
            },
            window,
            cx,
        );
    }

    fn restore_deleted_global_presets<T: LibraryPreset>(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let config = self.saved_config.clone();
        self.request_work(
            &GLOBAL_PRESET_WORK,
            GlobalPresetWork::RestoreDeleted(T::KIND),
            move |db| {
                preset_store::restore_deleted::<T>(db)
                    .map(|outcome| changed::<_, T>(db, &config, outcome))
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
                    view.global_presets_changed(&library, listed, presets, window, cx);
                    let refusals: Vec<String> =
                        outcome.refused.iter().map(ToString::to_string).collect();
                    library.update(cx, |library, cx| {
                        library.show_global_note::<T>(
                            (!refusals.is_empty()).then(|| refusals.join(" ")),
                            cx,
                        );
                    });
                }
                Err(error) => {
                    report_failure::<T>(
                        "restore_deleted",
                        "Could not restore the built-in presets",
                        &error,
                        window,
                        cx,
                    );
                }
            },
            window,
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
        let id = chat_library.presets.chosen_id(T::KIND, &self.saved_config);
        let pending = PendingEditor::new::<T>(id, Arrival::Settings(Section::Generation));
        self.close_settings(window, cx);
        self.open_library_editing(LibraryStart::GlobalPreset(pending), window, cx);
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
    use adamantine_core::preset::{DEFAULT_INSTRUCT_PRESET_ID, InstructPreset};
    use gpui::Task;

    use super::{GlobalPresets, PendingEditor, deletion_consequence, restoration_consequence};
    use crate::library::Arrival;
    use crate::settings_modal::Section;

    fn instruct_editor() -> Option<PendingEditor> {
        Some(PendingEditor::new::<InstructPreset>(
            DEFAULT_INSTRUCT_PRESET_ID,
            Arrival::Settings(Section::Generation),
        ))
    }

    #[test]
    fn a_pending_editor_is_handed_only_to_the_listing_of_its_own_kind() {
        let mut pending = instruct_editor();

        for kind in [PresetKind::Context, PresetKind::Reasoning] {
            assert!(PendingEditor::take_for(&mut pending, kind).is_none());
        }
        assert!(
            pending.is_some(),
            "another kind's listing leaves it waiting"
        );
        let taken = PendingEditor::take_for(&mut pending, PresetKind::Instruct);
        assert_eq!(taken.map(|editor| editor.kind), Some(PresetKind::Instruct));
        assert!(pending.is_none());
    }

    #[test]
    fn each_kind_reads_and_waits_for_its_editor_on_its_own() {
        let mut presets = GlobalPresets::default();
        presets.kind_mut(PresetKind::Instruct).pending_editor = instruct_editor();
        presets.kind_mut(PresetKind::Instruct).reading = Some(Task::ready(()));
        presets.kind_mut(PresetKind::Context).reading = Some(Task::ready(()));
        assert!(presets.busy());

        presets.kind_mut(PresetKind::Context).reading = None;
        assert!(presets.busy(), "the instruct reading is still under way");
        assert!(
            presets
                .kind_mut(PresetKind::Instruct)
                .pending_editor
                .is_some()
        );
        assert!(
            presets
                .kind_mut(PresetKind::Reasoning)
                .pending_editor
                .is_none()
        );

        presets.kind_mut(PresetKind::Instruct).reading = None;
        assert!(!presets.busy());
    }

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
