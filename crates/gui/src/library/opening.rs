//! Opening the editor of a row's object: on a new one, the stored one, or an unsaved copy of it.

use adamantine_app::macros;
use adamantine_app::system_prompts;
use adamantine_core::macros::Macro;
use adamantine_core::preset::PresetKind;
use gpui::{Context, Window};
use uuid::Uuid;

use super::context_editor::ContextEditor;
use super::editing::{Arrival, EditorRefused, EditorStart};
use super::instruct_editor::InstructEditor;
use super::items::{Item, RowId};
use super::macro_editor::{MacroDraft, MacroEditor};
use super::preset_form::GlobalDraft;
use super::reasoning_editor::ReasoningEditor;
use super::regex_editor::{RegexDraft, RegexEditor};
use super::request::{AnyPreset, with_preset_kind};
use super::sampling_editor::{PresetDraft, SamplingEditor};
use super::system_prompt_editor::{
    EditorDraft, SystemPromptDraft, SystemPromptEditor, SystemPromptEditorStart,
};
use super::world_book_draft::WorldBookDraft;
use super::world_book_editor::WorldBookEditor;
use super::{Kind, Library, LibraryEvent};

impl Library {
    /// The stored object `id` of the kind on show.
    fn stored_item(&self, id: &RowId) -> Result<&Item, EditorRefused> {
        self.browser
            .stored(self.browser.kind)
            .map_err(|_| EditorRefused::NotListed)?
            .iter()
            .find(|item| item.id() == *id)
            .ok_or(EditorRefused::NotStored)
    }

    /// Opens the editor on the stored object `id` of the kind on show, which finishing leaves as
    /// `arrival` says. A World book's opens once its owner has read the book.
    pub(super) fn edit_row(
        &mut self,
        id: &RowId,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        match self.stored_item(id)? {
            Item::WorldBook(book) => cx.emit(LibraryEvent::EditWorldBook(book.id)),
            Item::SamplingPreset(preset) => {
                self.open_preset_draft(preset.clone().into(), arrival, window, cx);
            }
            Item::GlobalPreset(entry) if entry.locked => return Err(EditorRefused::Locked),
            Item::GlobalPreset(entry) => {
                let (id, preset) = (entry.id, entry.preset.clone());
                self.open_global_draft(Some(id), preset, arrival, window, cx);
            }
            Item::SystemPrompt(entry) => {
                let start = SystemPromptEditorStart::Stored(entry.prompt.id);
                return self.open_system_prompt_draft(start, arrival, window, cx);
            }
            Item::RegexRule(listed) => {
                self.open_regex_draft(listed.stored.clone().into(), arrival, window, cx);
            }
            Item::Macro(listed) => {
                let draft = MacroDraft {
                    original_name: Some(listed.stored.name.clone()),
                    stored: listed.stored.clone(),
                };
                self.open_macro_draft(draft, arrival, window, cx);
            }
            Item::Theme(theme) => {
                let name = theme.name().to_owned();
                self.edit_theme(&name, arrival, window, cx);
            }
        }
        Ok(())
    }

    /// Shows the presets of `kind` and opens the editor on the stored preset `id`, for a user who
    /// asked for it from outside the Library, where finishing it leads back through `arrival`. An
    /// editor or import the Library already holds stays as it is, and a preset that is not stored
    /// or is locked leaves the list showing.
    pub(crate) fn edit_preset_from_outside(
        &mut self,
        kind: Kind,
        id: Uuid,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(kind, window, cx);
        let id = RowId::Object(id);
        self.edit_row(&id, arrival, window, cx)?;
        self.browser.select_id(&id, cx);
        Ok(())
    }

    /// Shows the Sampling presets and opens an editor on `start`, for a user who asked for it from
    /// outside the Library, as [`Self::edit_preset_from_outside`] does.
    pub(crate) fn edit_sampling_preset_from_outside(
        &mut self,
        start: EditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        match start {
            EditorStart::Stored(id) => {
                let kind = Kind::SamplingPreset;
                self.edit_preset_from_outside(kind, id, Arrival::Outside, window, cx)
            }
            EditorStart::Unsaved(draft) => self
                .open_preset_draft(draft, Arrival::Outside, window, cx)
                .then_some(())
                .ok_or(EditorRefused::Busy),
        }
    }

    /// Shows the System prompts and opens an editor on `start`, for a user who asked for it from
    /// outside the Library.
    pub(crate) fn edit_system_prompt_from_outside(
        &mut self,
        start: SystemPromptEditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(Kind::SystemPrompt, window, cx);
        self.open_system_prompt_draft(start, Arrival::Outside, window, cx)
    }

    pub(super) fn open_preset_draft(
        &mut self,
        draft: PresetDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_editor(arrival, window, cx, |window, cx| {
            SamplingEditor::new(draft, window, cx)
        })
    }

    pub(super) fn new_global_preset(
        &mut self,
        kind: PresetKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preset = with_preset_kind!(kind, T => T::default().into());
        self.open_global_draft(None, preset, Arrival::List, window, cx);
    }

    /// Opens the editor on `preset`, stored under `id` unless it is a new one.
    fn open_global_draft(
        &mut self,
        id: Option<Uuid>,
        preset: AnyPreset,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match preset {
            AnyPreset::Instruct(preset) => self.open_editor(arrival, window, cx, |window, cx| {
                InstructEditor::new(
                    GlobalDraft {
                        id,
                        preset: *preset,
                    },
                    window,
                    cx,
                )
            }),
            AnyPreset::Context(preset) => self.open_editor(arrival, window, cx, |window, cx| {
                ContextEditor::new(GlobalDraft { id, preset }, window, cx)
            }),
            AnyPreset::Reasoning(preset) => self.open_editor(arrival, window, cx, |window, cx| {
                ReasoningEditor::new(GlobalDraft { id, preset }, window, cx)
            }),
        };
    }

    pub(super) fn new_system_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_system_prompt_draft(SystemPromptEditorStart::New, Arrival::List, window, cx)
            .ok();
    }

    /// Opens the editor on `start`, which names a prompt of the list on show unless it is New.
    pub(super) fn open_system_prompt_draft(
        &mut self,
        start: SystemPromptEditorStart,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        let stored = |id| match self.stored_item(&RowId::Object(id))? {
            Item::SystemPrompt(entry) => Ok(entry),
            _ => Err(EditorRefused::NotStored),
        };
        let draft = match start {
            SystemPromptEditorStart::New => EditorDraft::unsaved(SystemPromptDraft::default()),
            SystemPromptEditorStart::Stored(id) => {
                let entry = stored(id)?;
                EditorDraft {
                    draft: entry.prompt.clone().into(),
                    builtin: entry.prompt.builtin,
                    usage: Some(entry.usage),
                }
            }
            SystemPromptEditorStart::Duplicate(id) => {
                let prompt = &stored(id)?.prompt;
                let others = self.browser.all().iter().filter_map(|item| match item {
                    Item::SystemPrompt(entry) => Some(&entry.prompt),
                    _ => None,
                });
                EditorDraft::unsaved(SystemPromptDraft {
                    id: None,
                    name: system_prompts::copy_name(&prompt.name, others),
                    content: prompt.content.clone(),
                })
            }
        };
        self.open_editor(arrival, window, cx, |window, cx| {
            SystemPromptEditor::new(draft, window, cx)
        })
        .then_some(())
        .ok_or(EditorRefused::Busy)
    }

    pub(super) fn open_regex_draft(
        &mut self,
        draft: RegexDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(arrival, window, cx, |window, cx| {
            RegexEditor::new(draft, window, cx)
        });
    }

    /// Opens a new Macro draft, which finishing leaves as `arrival` says.
    pub(crate) fn new_macro(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stored = Macro {
            name: String::new(),
            template: String::new(),
        };
        let draft = MacroDraft {
            original_name: None,
            stored,
        };
        self.open_macro_draft(draft, arrival, window, cx);
    }

    /// Opens the editor on an unsaved copy of the macro `id`.
    pub(super) fn duplicate_macro(
        &mut self,
        id: &RowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Item::Macro(listed)) = self.browser.get(id) else {
            return;
        };
        let names = self.browser.all().iter().map(Item::name);
        let stored = Macro {
            name: macros::copy_name(&listed.stored.name, names),
            template: listed.stored.template.clone(),
        };
        let draft = MacroDraft {
            original_name: None,
            stored,
        };
        self.open_macro_draft(draft, Arrival::List, window, cx);
    }

    fn open_macro_draft(
        &mut self,
        draft: MacroDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(arrival, window, cx, |window, cx| {
            MacroEditor::new(draft, window, cx)
        });
    }

    /// Opens an editor on an unsaved empty book, which only a save stores. Finishing it leads
    /// where `arrival` says. Returns whether it opened: see [`Self::open_editor`].
    pub(crate) fn new_world_book(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let books = self.browser.stored(Kind::WorldBook).unwrap_or_default();
        let draft = WorldBookDraft::blank(books.iter().map(Item::name));
        self.open_world_book_editor(draft, arrival, None, window, cx)
    }

    /// Shows the World books and opens the editor on `draft` with the entry at `entry` selected,
    /// or the first. Finishing leads where `arrival` says: back to the list, or out of the
    /// Library. Returns whether it opened: see [`Self::open_editor`].
    pub(crate) fn open_world_book_editor(
        &mut self,
        draft: WorldBookDraft,
        arrival: Arrival,
        entry: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_editor(arrival, window, cx, |window, cx| {
            WorldBookEditor::new(draft, entry, window, cx)
        })
    }
}
