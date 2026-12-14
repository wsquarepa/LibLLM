//! What the Library asks to be stored, for every kind the database holds: a change is stored off
//! the foreground together with a new reading of the list that shows it, and then shown in the
//! Library and wherever else the window uses what changed.

use std::path::Path;
use std::sync::Arc;

use adamantine_app::characters::{self, RoleId, SavedRole};
use adamantine_app::export_file::ExportFile;
use adamantine_app::preset_store::{self, PresetRestoreError};
use adamantine_app::presets::PresetLibrary;
use adamantine_app::{macros, regex_rules, sampling_presets, system_prompts, worldbooks};
use adamantine_config::ConfigError;
use adamantine_core::config::Config;
use adamantine_core::sampling::SamplingPreset;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, StoredPicture};
use anyhow::Context as _;
use gpui::{Context, Entity, Window};

use super::export::report_export_failure;
use super::library::refusal;
use super::library_questions::{deletion_question, restoration_question};
use super::work::{Exported, Read};
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{
    DRAFT_NOT_SAVED, Draft, ExportRequest, GlobalDraft, ItemId, Library, LibraryPreset,
    LibraryRequest, Listing, PresetDraft, RegexDraft, RoleSave, RowItem, StoredList,
    SystemPromptDraft, WorldBookDraft, with_preset_kind,
};
use crate::portrait::PortraitId;

const INVALID_TEMPLATE_EXPORTED: &str =
    "Its template is not valid, so importing the file is refused until the template is fixed";

/// What a change that was stored hands back for the one who asked for it.
enum Outcome {
    Done,
    Saved {
        /// The draft, under the identity it is stored by.
        draft: Box<Draft>,
        /// The picture stored with a character or persona.
        picture: Option<StoredPicture>,
        /// Why a World book was not attached to the session it was made for.
        unattached: Option<DbError>,
    },
    Copied(ItemId),
    PictureChanged(StoredPicture),
    /// Why built-in presets were left as they are, if any was.
    Restored(Option<String>),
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

impl From<anyhow::Result<Outcome>> for Stored {
    fn from(outcome: anyhow::Result<Outcome>) -> Self {
        Self {
            outcome,
            listing: None,
            settings: None,
            presets: None,
        }
    }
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
            with_preset_kind!(kind, T => T::listing(logged(list, preset_store::list(db))))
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
    Stored {
        listing: request
            .relists(stored)
            .then(|| read_list(db, config_path, list)),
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
    match request {
        LibraryRequest::Save(_, draft) => return save(db, Draft::clone(draft)),
        LibraryRequest::Rename(RowItem::WorldBook(id), name) => db.rename_worldbook(*id, name)?,
        LibraryRequest::Rename(RowItem::SamplingPreset(id), name) => {
            db.rename_preset::<SamplingPreset>(*id, name)?;
        }
        LibraryRequest::Rename(RowItem::GlobalPreset(kind, id), name) => {
            with_preset_kind!(kind, T => db.rename_preset::<T>(*id, name))?;
        }
        LibraryRequest::Duplicate(row) => {
            return Ok(Outcome::Copied(ItemId::Row(duplicate(db, *row)?)));
        }
        LibraryRequest::Delete(item) => delete(db, config_path, item)?,
        LibraryRequest::Restore(kind, id) => {
            let restored = with_preset_kind!(kind, T => preset_store::restore::<T>(db, *id));
            return match restored {
                Ok(()) => Ok(Outcome::Restored(None)),
                Err(PresetRestoreError::Database(error)) => Err(error.into()),
                Err(refused) => Ok(Outcome::Restored(Some(refused.to_string()))),
            };
        }
        LibraryRequest::RestoreDeleted(kind) => {
            let restored = with_preset_kind!(kind, T => preset_store::restore_deleted::<T>(db))?;
            let refused: Vec<String> = restored.refused.iter().map(ToString::to_string).collect();
            return Ok(Outcome::Restored(
                (!refused.is_empty()).then(|| refused.join(" ")),
            ));
        }
        LibraryRequest::ChangePicture(card, png) => {
            let stored = match card {
                PortraitId::Character(id) => db.set_character_picture(id, png),
                PortraitId::Persona(id) => db.set_persona_picture(id, png),
            };
            return Ok(Outcome::PictureChanged(
                stored.context("Could not store the picture")?,
            ));
        }
        LibraryRequest::SetGlobal { id, global } => {
            worldbooks::set_global(db, config_path, *id, *global)?;
        }
        LibraryRequest::SetRuleEnabled { id, enabled } => {
            db.set_regex_rule_enabled(*id, *enabled)?;
        }
        LibraryRequest::DuplicateRule(id) => {
            let copy = regex_rules::duplicate(db, *id)?;
            return Ok(Outcome::Copied(ItemId::RegexRule(copy)));
        }
        LibraryRequest::MoveRule { id, followers } => db.move_regex_rule(*id, followers)?,
    }
    Ok(Outcome::Done)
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

fn save(db: &mut Database, draft: Draft) -> anyhow::Result<Outcome> {
    let mut stored_picture = None;
    let mut unattached = None;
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
            unattached = draft
                .attach_to
                .as_deref()
                .and_then(|session| worldbooks::set_attached(db, session, id, true).err());
            Draft::WorldBook(WorldBookDraft {
                id: Some(id),
                attach_to: None,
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
        draft: Box::new(draft),
        picture: stored_picture,
        unattached,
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

fn save_global<T: LibraryPreset>(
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
        LibraryRequest::ChangePicture(..) => "Could not change the picture",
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
    /// Reads `lists` off the foreground and shows them in the open Library.
    pub(super) fn read_library_lists(
        &mut self,
        lists: impl IntoIterator<Item = StoredList>,
        cx: &mut Context<Self>,
    ) {
        for list in lists {
            self.read_library_list(Read::LibraryList(list), list, Self::show_listing, cx);
        }
    }

    /// Reads `list` under `key` and gives `show` what it read.
    pub(super) fn read_library_list(
        &mut self,
        key: Read,
        list: StoredList,
        show: impl FnOnce(&mut Self, Listing, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        self.read(
            key,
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

    /// Shows `listing` in the open Library, and its characters in the new-chat wizard.
    pub(super) fn show_listing(
        &mut self,
        listing: Listing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Listing::Cards(entries) = &listing {
            self.relist_new_chat(entries, window, cx);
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
                    if request.is_shown_at_once() {
                        let list = request.list();
                        let show = Self::library_list_changed;
                        view.read_library_list(Read::LibraryList(list), list, show, cx);
                    }
                    Stored::from(Err(error))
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
        if let (
            LibraryRequest::Save(editor, _),
            Ok(Outcome::Saved { draft, .. }),
            Some(Listing::SamplingPresets(Ok(presets))),
        ) = (request, &outcome, &listing)
            && let Draft::SamplingPreset(PresetDraft { id: Some(id), .. }) = draft.as_ref()
        {
            self.choose_in_wizard(*editor, presets, *id, window, cx);
        }
        if let Some(listing) = listing
            && !(request.is_shown_at_once() && self.shows_library_ahead())
        {
            // A reading still under way may predate the change.
            self.work.forget_read(&Read::LibraryList(request.list()));
            self.library_list_changed(listing, window, cx);
        }
        match presets {
            Some(Ok(presets)) => self.use_presets(Arc::new(presets), window, cx),
            Some(Err(error)) => {
                tracing::error!(error = %error_chain(&error), "app_view.reload_presets");
            }
            None => {}
        }
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                self.library_change_failed(library, request, reported, &error, window, cx);
                return;
            }
        };
        if let Outcome::Restored(Some(_)) = &outcome {
            tracing::warn!(list = ?request.list(), "app_view.preset_restore_refused");
        } else {
            tracing::info!(
                operation = request.operation(),
                list = ?request.list(),
                "app_view.library_change"
            );
        }
        if let Some(reported) = reported {
            reported.finish(window, cx);
        }
        match (request, outcome) {
            (
                LibraryRequest::Save(editor, _),
                Outcome::Saved {
                    draft,
                    picture,
                    unattached,
                },
            ) => {
                if let Some(error) = unattached {
                    Self::report_unattached_world_book(&error, window, cx);
                }
                if let (Some(ItemId::Card(card)), Some(picture)) = (draft.item(), picture) {
                    self.show_stored_picture(card, picture, cx);
                }
                library.update(cx, |library, cx| {
                    library.draft_saved(*editor, *draft, window, cx)
                });
            }
            (LibraryRequest::Rename(row, name), _) => {
                library.update(cx, |library, cx| {
                    library.rename_answered(*row, name, Ok(()), window, cx)
                });
            }
            (LibraryRequest::ChangePicture(card, _), Outcome::PictureChanged(picture)) => {
                self.show_stored_picture(card.clone(), picture, cx);
                self.relist_sessions(cx);
            }
            (LibraryRequest::Delete(item), _) if self.shows_library(library) => {
                library.update(cx, |library, cx| library.deleted(item, window, cx));
            }
            (
                LibraryRequest::Restore(kind, _) | LibraryRequest::RestoreDeleted(kind),
                Outcome::Restored(refused),
            ) => match refused {
                Some(reason) if !self.shows_library(library) => {
                    feedback::failure(failure_title(request), reason, window, cx);
                }
                refused => library.update(cx, |library, cx| {
                    with_preset_kind!(kind, T => library.show_global_note::<T>(refused, cx));
                }),
            },
            (_, Outcome::Copied(copy)) => {
                library.update(cx, |library, cx| library.select_item(&copy, window, cx));
            }
            _ => {}
        }
    }

    /// Whether the Library shows a change that is still being stored.
    fn shows_library_ahead(&self) -> bool {
        self.work
            .asked::<LibraryRequest>()
            .any(LibraryRequest::is_shown_at_once)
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
            | Listing::InstructPresets(_)
            | Listing::ContextPresets(_)
            | Listing::ReasoningPresets(_)
            | Listing::SystemPrompts(_)
            | Listing::Macros(_) => {}
        }
        self.show_listing(listing, window, cx);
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
            error = %error_chain(error.as_ref()),
            "app_view.library_change"
        );
        let reason = format!("{error:#}");
        if let Some(reported) = reported {
            reported.fail(reason, window, cx);
            return;
        }
        let shown = self.shows_library(library);
        let title = failure_title(request);
        match request {
            LibraryRequest::Save(editor, _) => library.update(cx, |library, cx| {
                library.refused(*editor, refusal(error), window, cx);
            }),
            LibraryRequest::Rename(row, name)
                if library.update(cx, |library, cx| {
                    library.rename_answered(*row, name, Err(&reason), window, cx)
                }) => {}
            LibraryRequest::ChangePicture(card, _) => {
                self.picture_change_failed(card.clone(), error, window, cx);
            }
            LibraryRequest::SetGlobal { id, .. }
                if shown && library.read(cx).selected_world_book() == Some(*id) =>
            {
                library.update(cx, |library, cx| library.note_world_book_switch(reason, cx));
            }
            _ if request.list() == StoredList::RegexRules => {
                let message = format!("{title}: {reason}");
                if shown {
                    library.update(cx, |library, cx| {
                        library.regex_change_failed(request, message, cx);
                    });
                } else {
                    feedback::failure("Could not change the regex rules", message, window, cx);
                }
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
