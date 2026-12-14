//! What the Library asks to be stored, for every kind the database holds: a change is stored off
//! the foreground together with a new reading of the list that shows it, and then shown in the
//! Library and wherever else the window uses what changed.

use std::path::Path;
use std::sync::Arc;

use adamantine_app::characters::{self, RoleId, SavedRole};
use adamantine_app::export_file::ExportFile;
use adamantine_app::preset_store::{self, GlobalPreset, PresetEntry, PresetRestoreError};
use adamantine_app::presets::PresetLibrary;
use adamantine_app::{macros, regex_rules, sampling_presets, system_prompts, worldbooks};
use adamantine_config::ConfigError;
use adamantine_core::config::Config;
use adamantine_core::preset::PresetKind;
use adamantine_core::sampling::SamplingPreset;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, StoredPicture};
use anyhow::Context as _;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::export::report_export_failure;
use super::library::{PICTURE_NOT_CHANGED, refusal};
use super::library_questions::{deletion_question, restoration_question};
use super::work::{Exported, Read};
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::draft_identity::RoleSave;
use crate::library::editing::DRAFT_NOT_SAVED;
use crate::library::editor::EditorId;
use crate::library::preset_form::GlobalDraft;
use crate::library::regex_editor::RegexDraft;
use crate::library::request::{
    AnyPreset, Draft, ExportRequest, ItemId, LibraryRequest, Listing, Relists, RowItem, StoredList,
    with_preset_kind,
};
use crate::library::sampling_editor::PresetDraft;
use crate::library::system_prompt_editor::SystemPromptDraft;
use crate::library::world_book_draft::WorldBookDraft;
use crate::library::{Kind, Library};
use crate::portrait::PortraitId;

const INVALID_TEMPLATE_EXPORTED: &str =
    "Its template is not valid, so importing the file is refused until the template is fixed";

/// What was stored, and what the one who asked for it is answered with.
enum Outcome {
    Saved {
        editor: EditorId,
        /// The draft, under the identity it is stored by.
        draft: Box<Draft>,
        /// The picture stored with a character or persona.
        picture: Option<StoredPicture>,
    },
    Renamed(RowItem, String),
    /// The copy.
    Copied(ItemId),
    Deleted(ItemId),
    /// What was restored, and why built-in presets were left as they are, if any was.
    Restored(PresetKind, Option<String>),
    PictureChanged(PortraitId, StoredPicture),
    /// A switch or a move, which the list alone shows.
    Listed,
}

impl Outcome {
    /// What a log names the object by that `request` left: the new one, after a first save or a
    /// copy.
    fn item(&self, request: &LibraryRequest) -> Option<Uuid> {
        let item = match self {
            Self::Saved { draft, .. } => draft.item(),
            Self::Copied(copy) => Some(copy.clone()),
            Self::Renamed(..)
            | Self::Deleted(_)
            | Self::Restored(..)
            | Self::PictureChanged(..)
            | Self::Listed => request.item(),
        };
        item?.uuid()
    }
}

/// A change and what it left, read on the same connection.
struct Stored {
    outcome: anyhow::Result<Outcome>,
    listing: Option<Listing>,
    /// `config.toml` again, after a change that writes it.
    settings: Option<Result<Config, ConfigError>>,
    /// The presets turns are built from again, after a change to one of them.
    presets: Option<Result<PresetLibrary, DbError>>,
}

/// `presets` as the Library lists the presets of every kind.
fn any_presets<T: Into<AnyPreset>>(presets: Vec<PresetEntry<T>>) -> Vec<PresetEntry<AnyPreset>> {
    let presets = presets.into_iter().map(|entry| PresetEntry {
        id: entry.id,
        preset: entry.preset.into(),
        origin: entry.origin,
        locked: entry.locked,
    });
    presets.collect()
}

/// `list` as the database holds it. Why it could not be read is logged here.
pub(super) fn read_list(db: &Database, config_path: &Path, list: StoredList) -> Listing {
    fn logged<T, E: Into<anyhow::Error>>(
        list: StoredList,
        listed: Result<T, E>,
    ) -> anyhow::Result<T> {
        listed.map_err(Into::into).inspect_err(|error| {
            tracing::error!(?list, error = %error_chain(error.as_ref()), "app_view.library_list");
        })
    }
    match list {
        StoredList::Cards => Listing::Cards(logged(list, characters::list_library(db))),
        StoredList::WorldBooks => {
            Listing::WorldBooks(logged(list, worldbooks::list(db, config_path)))
        }
        StoredList::SamplingPresets => {
            Listing::SamplingPresets(logged(list, db.list_sampling_presets()))
        }
        StoredList::GlobalPresets(kind) => {
            let presets =
                with_preset_kind!(kind, T => preset_store::list::<T>(db).map(any_presets));
            Listing::GlobalPresets(kind, logged(list, presets))
        }
        StoredList::SystemPrompts => Listing::SystemPrompts(logged(list, system_prompts::list(db))),
        StoredList::RegexRules => Listing::RegexRules(logged(list, db.list_regex_rules())),
        StoredList::Macros => Listing::Macros(logged(list, db.list_macros())),
    }
}

fn store(db: &mut Database, config_path: &Path, request: &LibraryRequest) -> Stored {
    let outcome = change(db, config_path, request);
    let stored = outcome.is_ok();
    let list = request.list();
    let relists = match request.relists() {
        Relists::Always | Relists::ShownAtOnce => true,
        Relists::OnceStored => stored,
        Relists::Never => false,
    };
    Stored {
        listing: relists.then(|| read_list(db, config_path, list)),
        settings: (stored && request.writes_settings())
            .then(|| adamantine_config::load_at(config_path)),
        presets: (stored && matches!(list, StoredList::GlobalPresets(_)))
            .then(|| PresetLibrary::load(db)),
        outcome,
    }
}

fn change(
    db: &mut Database,
    config_path: &Path,
    request: &LibraryRequest,
) -> anyhow::Result<Outcome> {
    Ok(match request {
        LibraryRequest::Save(editor, draft) => save(db, *editor, Draft::clone(draft))?,
        LibraryRequest::Rename(row, name) => {
            rename(db, *row, name)?;
            Outcome::Renamed(*row, name.clone())
        }
        LibraryRequest::Duplicate(row) => Outcome::Copied(ItemId::Row(duplicate(db, *row)?)),
        LibraryRequest::Delete(item) => {
            delete(db, config_path, item)?;
            Outcome::Deleted(item.clone())
        }
        LibraryRequest::Restore(kind, id) => {
            match with_preset_kind!(kind, T => preset_store::restore::<T>(db, *id)) {
                Ok(()) => Outcome::Restored(*kind, None),
                Err(PresetRestoreError::Database(error)) => return Err(error.into()),
                Err(refused) => Outcome::Restored(*kind, Some(refused.to_string())),
            }
        }
        LibraryRequest::RestoreDeleted(kind) => {
            let restored = with_preset_kind!(kind, T => preset_store::restore_deleted::<T>(db))?;
            let refused: Vec<String> = restored.refused.iter().map(ToString::to_string).collect();
            Outcome::Restored(*kind, (!refused.is_empty()).then(|| refused.join(" ")))
        }
        LibraryRequest::ChangePicture(card, png) => {
            let stored = match card {
                PortraitId::Character(id) => db.set_character_picture(id, png),
                PortraitId::Persona(id) => db.set_persona_picture(id, png),
            };
            Outcome::PictureChanged(card.clone(), stored.context("Could not store the picture")?)
        }
        LibraryRequest::SetGlobal { id, global } => {
            worldbooks::set_global(db, config_path, *id, *global)?;
            Outcome::Listed
        }
        LibraryRequest::SetRuleEnabled { id, enabled } => {
            db.set_regex_rule_enabled(*id, *enabled)?;
            Outcome::Listed
        }
        LibraryRequest::DuplicateRule(id) => {
            Outcome::Copied(ItemId::RegexRule(regex_rules::duplicate(db, *id)?))
        }
        LibraryRequest::MoveRule { id, followers } => {
            db.move_regex_rule(*id, followers)?;
            Outcome::Listed
        }
    })
}

fn rename(db: &mut Database, row: RowItem, name: &str) -> Result<(), DbError> {
    match row {
        RowItem::WorldBook(id) => db.rename_worldbook(id, name),
        RowItem::SamplingPreset(id) => db.rename_preset::<SamplingPreset>(id, name),
        RowItem::GlobalPreset(kind, id) => {
            with_preset_kind!(kind, T => db.rename_preset::<T>(id, name))
        }
    }
}

fn duplicate(db: &mut Database, row: RowItem) -> Result<RowItem, DbError> {
    Ok(match row {
        RowItem::WorldBook(id) => RowItem::WorldBook(worldbooks::duplicate(db, id)?),
        RowItem::SamplingPreset(id) => {
            RowItem::SamplingPreset(sampling_presets::duplicate_as_copy(db, id)?)
        }
        RowItem::GlobalPreset(kind, id) => {
            let copy = with_preset_kind!(kind, T => preset_store::duplicate::<T>(db, id))?;
            RowItem::GlobalPreset(kind, copy)
        }
    })
}

fn delete(db: &mut Database, config_path: &Path, item: &ItemId) -> anyhow::Result<()> {
    match item {
        ItemId::Card(PortraitId::Character(id)) => {
            characters::delete_character(db, id)?;
        }
        ItemId::Card(PortraitId::Persona(id)) => {
            characters::delete_persona(db, config_path, id)?;
        }
        ItemId::Row(RowItem::WorldBook(id)) => worldbooks::delete(db, config_path, *id)?,
        ItemId::Row(RowItem::SamplingPreset(id)) => {
            db.delete_sampling_preset(*id)?;
        }
        ItemId::Row(RowItem::GlobalPreset(kind, id)) => {
            with_preset_kind!(kind, T => preset_store::delete::<T>(db, config_path, *id))?;
        }
        ItemId::SystemPrompt(id) => db.delete_system_prompt(*id)?,
        ItemId::RegexRule(id) => db.delete_regex_rule(*id)?,
        ItemId::Macro(name) => db.delete_macro(name)?,
    }
    Ok(())
}

fn save(db: &mut Database, editor: EditorId, draft: Draft) -> anyhow::Result<Outcome> {
    let mut stored_picture = None;
    let draft = match draft {
        Draft::Character(draft) => {
            let (draft, picture) = save_role(db, draft)?;
            stored_picture = picture;
            Draft::Character(draft)
        }
        Draft::Persona(draft) => {
            let (draft, picture) = save_role(db, draft)?;
            stored_picture = picture;
            Draft::Persona(draft)
        }
        Draft::WorldBook(draft) => {
            let id = worldbooks::save(db, draft.id, &draft.book())?;
            Draft::WorldBook(WorldBookDraft {
                id: Some(id),
                ..draft
            })
        }
        Draft::SamplingPreset(draft) => {
            let PresetDraft { id, name, params } = &draft;
            let id = match id {
                Some(id) => db.save_sampling_preset(*id, name, params).map(|()| *id)?,
                None => sampling_presets::create(db, name, params)?,
            };
            Draft::SamplingPreset(PresetDraft {
                id: Some(id),
                ..draft
            })
        }
        Draft::InstructPreset(draft) => Draft::InstructPreset(save_global(db, draft)?),
        Draft::ContextPreset(draft) => Draft::ContextPreset(save_global(db, draft)?),
        Draft::ReasoningPreset(draft) => Draft::ReasoningPreset(save_global(db, draft)?),
        Draft::SystemPrompt(draft) => {
            let SystemPromptDraft { id, name, content } = &draft;
            let id = match id {
                Some(id) => db.update_system_prompt(*id, name, content).map(|()| *id)?,
                None => system_prompts::create(db, name, content)?,
            };
            Draft::SystemPrompt(SystemPromptDraft {
                id: Some(id),
                ..draft
            })
        }
        Draft::RegexRule(RegexDraft { id, rule }) => {
            let id = match id {
                Some(id) => db.update_regex_rule(id, &rule).map(|()| id)?,
                None => regex_rules::create(db, &rule)?,
            };
            Draft::RegexRule(RegexDraft { id: Some(id), rule })
        }
        Draft::Macro(mut draft) => {
            match &draft.original_name {
                Some(original) => db.update_macro(original, &draft.stored)?,
                None => db.insert_macro(&draft.stored)?,
            }
            draft.original_name = Some(draft.stored.name.clone());
            Draft::Macro(draft)
        }
    };
    Ok(Outcome::Saved {
        editor,
        draft: Box::new(draft),
        picture: stored_picture,
    })
}

fn save_role<Id: RoleId + Send + Sync + 'static>(
    db: &mut Database,
    draft: RoleSave<Id>,
) -> anyhow::Result<(RoleSave<Id>, Option<StoredPicture>)> {
    let png = draft.picture_png.clone();
    let SavedRole { id, picture } = characters::save(db, draft.id, &draft.document, png)?;
    let stored = RoleSave {
        id: Some(id),
        ..draft
    };
    Ok((stored, picture))
}

fn save_global<T: GlobalPreset>(
    db: &Database,
    GlobalDraft { id, preset }: GlobalDraft<T>,
) -> anyhow::Result<GlobalDraft<T>> {
    let id = match id {
        Some(id) => preset_store::save(db, id, &preset).map(|()| id)?,
        None => preset_store::create_checked(db, &preset)?,
    };
    Ok(GlobalDraft {
        id: Some(id),
        preset,
    })
}

/// The file `request` is written to, and what the user must know about it.
fn read_export(
    db: &Database,
    request: &ExportRequest,
) -> anyhow::Result<(ExportFile, Option<&'static str>)> {
    Ok(match request {
        ExportRequest::WorldBook(id) => (worldbooks::export(db, *id)?, None),
        ExportRequest::GlobalPreset(kind, id) => {
            let file = with_preset_kind!(kind, T => preset_store::export::<T>(db, *id))?;
            (file, None)
        }
        ExportRequest::Macro(name) => {
            let export = macros::export(db, name)?;
            let caveat = export.template_error.map(|_| INVALID_TEMPLATE_EXPORTED);
            (export.file, caveat)
        }
    })
}

/// What a deletion of `item` is called, as the title and the danger button of its question.
fn deletion_verb(item: &ItemId) -> &'static str {
    match item {
        ItemId::Card(PortraitId::Character(_)) => "Delete character",
        ItemId::Card(PortraitId::Persona(_)) => "Delete persona",
        ItemId::Row(RowItem::WorldBook(_)) => "Delete World book",
        ItemId::Row(RowItem::SamplingPreset(_) | RowItem::GlobalPreset(..)) => "Delete preset",
        ItemId::SystemPrompt(_) => "Delete system prompt",
        ItemId::RegexRule(_) => "Delete rule",
        ItemId::Macro(_) => "Delete macro",
    }
}

/// What is said of `request` when it was not stored.
fn failure_title(request: &LibraryRequest) -> &'static str {
    match request {
        LibraryRequest::Save(..) => DRAFT_NOT_SAVED,
        LibraryRequest::Rename(RowItem::WorldBook(_), _) => "Could not rename the World book",
        LibraryRequest::Rename(..) => "Could not rename the preset",
        LibraryRequest::Duplicate(RowItem::WorldBook(_)) => "Could not duplicate the World book",
        LibraryRequest::Duplicate(_) => "Could not duplicate the preset",
        LibraryRequest::Delete(item) => match item {
            ItemId::Card(PortraitId::Character(_)) => "Could not delete the character",
            ItemId::Card(PortraitId::Persona(_)) => "Could not delete the persona",
            ItemId::Row(RowItem::WorldBook(_)) => "Could not delete the World book",
            ItemId::Row(_) => "Could not delete the preset",
            ItemId::SystemPrompt(_) => "Could not delete the system prompt",
            ItemId::RegexRule(_) => "Could not delete the rule",
            ItemId::Macro(_) => "Could not delete the macro",
        },
        LibraryRequest::Restore(..) => "Could not restore the preset",
        LibraryRequest::RestoreDeleted(_) => "Could not restore the built-in presets",
        LibraryRequest::ChangePicture(..) => PICTURE_NOT_CHANGED,
        LibraryRequest::SetGlobal { global: true, .. } => {
            "Could not attach the World book to every session"
        }
        LibraryRequest::SetGlobal { global: false, .. } => {
            "Could not detach the World book from every session"
        }
        LibraryRequest::SetRuleEnabled { enabled: true, .. } => "Could not turn the rule on",
        LibraryRequest::SetRuleEnabled { enabled: false, .. } => "Could not turn the rule off",
        LibraryRequest::DuplicateRule(_) => "Could not duplicate the rule",
        LibraryRequest::MoveRule { .. } => "Could not move the rule",
    }
}

impl AppView {
    /// Reads again every list that an import may have changed, for whatever shows it.
    pub(super) fn relist_after_import(&mut self, cx: &mut Context<Self>) {
        self.recheck_new_chat_cards(cx);
        self.read_library_lists(StoredList::ALL, cx);
    }

    /// Reads `lists` off the foreground and shows them (see [`Self::show_listing`]).
    pub(super) fn read_library_lists(
        &mut self,
        lists: impl IntoIterator<Item = StoredList>,
        cx: &mut Context<Self>,
    ) {
        for list in lists {
            self.read_library_list(list, Self::show_listing, cx);
        }
    }

    /// Reads `list` and gives `show` what it read.
    fn read_library_list(
        &mut self,
        list: StoredList,
        show: impl FnOnce(&mut Self, Listing, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        self.read(
            Read::LibraryList(list),
            move |db| Ok::<_, DbError>(read_list(db, &config_path, list)),
            move |view, listing, window, cx| {
                let listing = listing.unwrap_or_else(|error| {
                    tracing::error!(?list, error = %error_chain(error.as_ref()), "app_view.library_list");
                    list.unread(error)
                });
                show(view, listing, window, cx);
            },
            cx,
        );
    }

    /// Shows `listing` in the open Library and the new-chat wizard, and its Macros in the composer's
    /// drawer.
    pub(super) fn show_listing(
        &mut self,
        listing: Listing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.relist_new_chat(&listing, window, cx);
        if let Listing::Macros(listed) = &listing {
            self.chat
                .update(cx, |chat, cx| chat.show_macros(listed, cx));
        }
        if let Some(library) = self.library().cloned() {
            library.update(cx, |library, cx| library.show(listing, window, cx));
        }
    }

    /// Stores `request`, which `library` asked for, after asking the user about one that destroys
    /// something.
    pub(super) fn change_library(
        &mut self,
        library: &Entity<Library>,
        request: LibraryRequest,
        cx: &mut Context<Self>,
    ) {
        match &request {
            LibraryRequest::Delete(_) | LibraryRequest::Restore(..) => {
                self.ask_library_change(library.clone(), request, cx);
                return;
            }
            LibraryRequest::Save(_, draft) => {
                if let Some(card) = draft.replaces_picture_of() {
                    self.drop_picture_change(library, card, cx);
                }
            }
            _ => {}
        }
        self.store_library_change(library.clone(), request, None, cx);
    }

    /// Reads what `request` destroys, asks the user about it and then stores it. An editor or import
    /// opened meanwhile stays as it is, without the question over it.
    fn ask_library_change(
        &mut self,
        library: Entity<Library>,
        request: LibraryRequest,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        let settings = self.saved(cx).clone();
        let asked = request.clone();
        self.read(
            Read::OpensNext,
            move |db| -> anyhow::Result<_> {
                match &asked {
                    LibraryRequest::Delete(item) => {
                        let verb = deletion_verb(item);
                        let question = deletion_question(db, &config_path, &settings, item)?;
                        Ok((verb, question, verb))
                    }
                    LibraryRequest::Restore(kind, id) => Ok((
                        "Restore built-in preset",
                        restoration_question(db, *kind, *id)?,
                        "Restore built-in",
                    )),
                    other => anyhow::bail!("nothing is asked before a {}", other.operation()),
                }
            },
            move |view, question, window, cx| {
                let (title, question, verb) = match question {
                    Ok(question) => question,
                    Err(error) => {
                        view.library_change_failed(&library, &request, None, &error, window, cx);
                        return;
                    }
                };
                if library.read(cx).holds_editor_or_import() {
                    return;
                }
                let this = cx.weak_entity();
                let list = request.list();
                let confirmed = move |reported, cx: &mut gpui::App| {
                    this.update(cx, |view, cx| {
                        view.store_library_change(library.clone(), request.clone(), reported, cx);
                    })
                    .ok();
                };
                match list {
                    StoredList::Cards | StoredList::WorldBooks | StoredList::Macros => {
                        confirm::destructive_reported(
                            title,
                            question,
                            verb,
                            window,
                            cx,
                            move |reported, _, cx| confirmed(Some(reported), cx),
                        );
                    }
                    StoredList::SamplingPresets
                    | StoredList::GlobalPresets(_)
                    | StoredList::SystemPrompts
                    | StoredList::RegexRules => {
                        confirm::destructive(title, question, verb, window, cx, move |_, cx| {
                            confirmed(None, cx);
                        });
                    }
                }
            },
            cx,
        );
    }

    /// Stores `request` and shows what it left. The answer goes to the question that `reported`
    /// answers, when one is still open, and to `library`.
    pub(super) fn store_library_change(
        &mut self,
        library: Entity<Library>,
        request: LibraryRequest,
        reported: Option<Reported>,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        let asked = request.clone();
        self.write(
            request.clone(),
            move |db| Ok::<_, DbError>(store(db, &config_path, &asked)),
            move |view, stored, window, cx| {
                let stored = stored.unwrap_or_else(|error| {
                    if request.relists() == Relists::ShownAtOnce {
                        view.read_library_list(request.list(), Self::library_list_changed, cx);
                    }
                    Stored {
                        outcome: Err(error),
                        listing: None,
                        settings: None,
                        presets: None,
                    }
                });
                view.library_changed(&library, &request, reported, stored, window, cx);
            },
            cx,
        );
    }

    /// Shows what `request` left wherever it shows, then answers the one who asked for it.
    fn library_changed(
        &mut self,
        library: &Entity<Library>,
        request: &LibraryRequest,
        reported: Option<Reported>,
        stored: Stored,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Stored {
            outcome,
            listing,
            settings,
            presets,
        } = stored;
        if let Some(settings) = settings {
            self.settings_read(settings, window, cx);
        }
        if let Some(listing) = listing
            && !(request.relists() == Relists::ShownAtOnce && self.shows_library_ahead())
        {
            // A reading still under way may predate the change.
            self.work.forget_read(&Read::LibraryList(request.list()));
            self.library_list_changed(listing, window, cx);
        }
        if let Some(presets) = presets {
            // A reading still under way may predate the change.
            self.work.forget_read(&Read::Presets);
            self.presets_read(presets.map_err(Into::into), window, cx);
        }
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                self.library_change_failed(library, request, reported, &error, window, cx);
                return;
            }
        };
        let item = outcome.item(request).map(tracing::field::display);
        if let Outcome::Restored(_, Some(_)) = &outcome {
            tracing::warn!(list = ?request.list(), item, "app_view.preset_restore_refused");
        } else {
            tracing::info!(
                operation = request.operation(),
                list = ?request.list(),
                item,
                "app_view.library_change"
            );
        }
        if let Some(reported) = reported {
            reported.finish(window, cx);
        }
        match outcome {
            Outcome::Saved {
                editor,
                draft,
                picture,
            } => {
                let item = draft.item();
                let stored = item.as_ref().and_then(ItemId::uuid);
                if let (Some(ItemId::Card(card)), Some(picture)) = (item, picture) {
                    self.show_stored_picture(card, picture, cx);
                }
                if let (Some(on_saved), Some(id)) = (library.read(cx).on_saved(editor), stored) {
                    on_saved(self, id, window, cx);
                }
                library.update(cx, |library, cx| {
                    library.draft_saved(editor, *draft, window, cx)
                });
            }
            Outcome::Renamed(row, name) => {
                library.update(cx, |library, cx| {
                    library.rename_answered(row, &name, Ok(()), window, cx)
                });
            }
            Outcome::Copied(copy) => {
                library.update(cx, |library, cx| library.select_item(&copy, window, cx));
            }
            Outcome::Deleted(item) => {
                if self.shows_library(library) {
                    library.update(cx, |library, cx| library.deleted(&item, window, cx));
                }
            }
            Outcome::Restored(kind, Some(reason)) => {
                let title = failure_title(request);
                self.say_at_list(library, kind.into(), title, reason, window, cx);
            }
            Outcome::Restored(kind, None) => {
                library.update(cx, |library, cx| library.show_note(kind.into(), None, cx));
            }
            Outcome::PictureChanged(card, picture) => {
                self.show_stored_picture(card, picture, cx);
                self.relist_sessions(cx);
            }
            Outcome::Listed => {}
        }
    }

    /// Reads the presets turns are built from again, after an import, which may have stored some.
    pub(super) fn reread_presets(&mut self, cx: &mut Context<Self>) {
        self.read(Read::Presets, PresetLibrary::load, Self::presets_read, cx);
    }

    fn presets_read(
        &mut self,
        presets: anyhow::Result<PresetLibrary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match presets {
            Ok(presets) => self.use_presets(Arc::new(presets), window, cx),
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.reload_presets");
            }
        }
    }

    /// Whether the Library shows a change that is still being stored.
    fn shows_library_ahead(&self) -> bool {
        self.work
            .asked::<LibraryRequest>()
            .any(|asked| asked.relists() == Relists::ShownAtOnce)
    }

    /// Shows `listing`, read after a change, in the Library and wherever else it is used.
    fn library_list_changed(
        &mut self,
        listing: Listing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &listing {
            Listing::Cards(_) => self.relist_sessions(cx),
            Listing::WorldBooks(_) => self.publish_world_book_chip(cx),
            Listing::SamplingPresets(_) => self.publish_sampling_chip(cx),
            Listing::RegexRules(Ok(rules)) => {
                self.use_regex_rules(rules.iter().map(|stored| stored.rule.clone()).collect(), cx);
            }
            Listing::RegexRules(Err(error)) if self.library().is_none() => {
                feedback::failure(
                    "Could not read the regex rules",
                    format!("The chat still shows the rules as they were: {error:#}"),
                    window,
                    cx,
                );
            }
            Listing::RegexRules(Err(_))
            | Listing::GlobalPresets(..)
            | Listing::SystemPrompts(_)
            | Listing::Macros(_) => {}
        }
        self.show_listing(listing, window, cx);
    }

    /// Says `reason` at the list of `kind` in `library`, or in a toast titled `title` while that list
    /// is not on show or is empty.
    fn say_at_list(
        &self,
        library: &Entity<Library>,
        kind: Kind,
        title: &'static str,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let said = self.shows_library(library)
            && library.update(cx, |library, cx| {
                library.show_note(kind, Some(reason.clone()), cx)
            });
        if !said {
            feedback::failure(title, reason, window, cx);
        }
    }

    /// Says why `request` was not stored where it was asked for: in the question that `reported`
    /// answers, in its editor or its row, at the switch or above the list, or in a toast once that
    /// is off the screen.
    fn library_change_failed(
        &mut self,
        library: &Entity<Library>,
        request: &LibraryRequest,
        reported: Option<Reported>,
        error: &anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(
            operation = request.operation(),
            list = ?request.list(),
            item = request.item().and_then(|item| item.uuid()).map(tracing::field::display),
            error = %error_chain(error.as_ref()),
            "app_view.library_change"
        );
        let reason = format!("{error:#}");
        if let Some(reported) = reported {
            reported.fail(reason, window, cx);
            return;
        }
        let title = failure_title(request);
        match request {
            LibraryRequest::Save(editor, _) => library.update(cx, |library, cx| {
                library.refused(*editor, refusal(error), window, cx);
            }),
            LibraryRequest::Rename(row, name) => {
                let answered = library.update(cx, |library, cx| {
                    library.rename_answered(*row, name, Err(&reason), window, cx)
                });
                if !answered {
                    feedback::failure(title, reason, window, cx);
                }
            }
            LibraryRequest::ChangePicture(card, _) => {
                self.picture_change_failed(card.clone(), error, window, cx);
            }
            LibraryRequest::SetGlobal { id, .. }
                if self.shows_library(library) && library.read(cx).selected_row() == Some(*id) =>
            {
                library.update(cx, |library, cx| {
                    library.show_note(Kind::WorldBook, Some(reason), cx);
                });
            }
            _ if request.list() == StoredList::RegexRules => {
                if let LibraryRequest::MoveRule { .. } = request {
                    library.update(cx, |library, cx| library.rule_not_moved(cx));
                }
                let kind = Kind::RegexRule;
                let message = format!("{title}: {reason}");
                let title = "Could not change the regex rules";
                self.say_at_list(library, kind, title, message, window, cx);
            }
            _ => feedback::failure(title, reason, window, cx),
        }
    }

    /// Reads what `request` names, asks where to save it with the platform's dialog, writes its
    /// file there and toasts the path. A cancelled dialog does nothing.
    pub(super) fn export_from_library(&mut self, request: ExportRequest, cx: &mut Context<Self>) {
        let failed = match &request {
            ExportRequest::WorldBook(_) => "Could not export the World book",
            ExportRequest::GlobalPreset(..) => "Could not export the preset",
            ExportRequest::Macro(_) => "Could not export the macro",
        };
        self.read(
            Read::Export(Exported::FromLibrary(request.clone())),
            move |db| read_export(db, &request),
            move |view, exported, window, cx| match exported {
                Ok((file, caveat)) => view.save_export(file, failed, caveat, window, cx),
                Err(error) => report_export_failure(failed, &error, window, cx),
            },
            cx,
        );
    }
}
