//! What the Library does with the answer to a [`LibraryRequest`](super::LibraryRequest): the lists
//! it shows again, and the editor, row or cursor the answer is for.

use adamantine_app::preset_store::PresetEntry;
use adamantine_app::worldbooks::WorldBookSummary;
use adamantine_core::sampling::SamplingPreset;
use adamantine_core::text::folded_name;
use gpui::{Context, Window};

use super::Library;
use super::character_editor::CharacterEditor;
use super::context_editor::ContextEditor;
use super::editor::EditorId;
use super::instruct_editor::InstructEditor;
use super::macro_editor::MacroEditor;
use super::persona_editor::PersonaEditor;
use super::reasoning_editor::ReasoningEditor;
use super::regex_editor::RegexEditor;
use super::request::{Draft, ItemId, Listing, RowItem, with_preset_kind};
use super::sampling_editor::SamplingEditor;
use super::system_prompt_editor::SystemPromptEditor;
use super::world_book_editor::WorldBookEditor;

impl Library {
    /// Shows `listing` in place of what its list showed, and keeps the selection.
    pub(crate) fn show(&mut self, listing: Listing, window: &mut Window, cx: &mut Context<Self>) {
        match listing {
            Listing::Cards(entries) => self.load(entries, cx),
            Listing::WorldBooks(listed) => self.show_world_books(listed, cx),
            Listing::SamplingPresets(listed) => self.show_presets(listed, cx),
            Listing::InstructPresets(listed) => self.show_global_presets(listed, cx),
            Listing::ContextPresets(listed) => self.show_global_presets(listed, cx),
            Listing::ReasoningPresets(listed) => self.show_global_presets(listed, cx),
            Listing::SystemPrompts(listed) => self.show_system_prompts(listed, cx),
            Listing::RegexRules(listed) => self.show_regex_rules(listed, window, cx),
            Listing::Macros(listed) => self.show_macros(listed, cx),
        }
    }

    /// Puts the cursor of its list on `item`.
    pub(crate) fn select_item(
        &mut self,
        item: &ItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            ItemId::Card(card) => self.select_card(card, cx),
            ItemId::Row(RowItem::WorldBook(id)) => self.select_world_book(*id, cx),
            ItemId::Row(RowItem::SamplingPreset(id)) => self.select_preset(*id, cx),
            ItemId::Row(RowItem::GlobalPreset(kind, id)) => {
                with_preset_kind!(kind, T => self.select_global_preset::<T>(*id, cx));
            }
            ItemId::SystemPrompt(id) => self.select_system_prompt(*id, cx),
            ItemId::RegexRule(id) => self.select_regex_rule(*id, window, cx),
            ItemId::Macro(name) => self.select_macro(folded_name(name), cx),
        }
    }

    /// Answers `editor`, whose draft is stored as `draft`, as [`Self::saved`] does.
    pub(crate) fn draft_saved(
        &mut self,
        editor: EditorId,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = draft.item();
        let select = move |library: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(item) = &item {
                library.select_item(item, window, cx);
            }
        };
        match draft {
            Draft::Character(stored) => {
                self.saved::<CharacterEditor>(editor, stored, select, window, cx);
            }
            Draft::Persona(stored) => {
                self.saved::<PersonaEditor>(editor, stored, select, window, cx);
            }
            Draft::WorldBook(stored) => {
                self.saved::<WorldBookEditor>(editor, stored, select, window, cx);
            }
            Draft::SamplingPreset(stored) => {
                self.saved::<SamplingEditor>(editor, stored, select, window, cx);
            }
            Draft::InstructPreset(stored) => {
                self.saved::<InstructEditor>(editor, stored, select, window, cx);
            }
            Draft::ContextPreset(stored) => {
                self.saved::<ContextEditor>(editor, stored, select, window, cx);
            }
            Draft::ReasoningPreset(stored) => {
                self.saved::<ReasoningEditor>(editor, stored, select, window, cx);
            }
            Draft::SystemPrompt(stored) => {
                let on_saved = self
                    .editor::<SystemPromptEditor>()
                    .filter(|_| self.holds_editor(editor))
                    .and_then(|form| form.read(cx).on_saved.clone())
                    .zip(stored.id);
                self.saved::<SystemPromptEditor>(editor, stored, select, window, cx);
                if let Some((on_saved, id)) = on_saved {
                    window.defer(cx, move |window, cx| on_saved(id, window, cx));
                }
            }
            Draft::RegexRule(stored) => {
                self.saved::<RegexEditor>(editor, stored, select, window, cx);
            }
            Draft::Macro(stored) => self.saved::<MacroEditor>(editor, stored, select, window, cx),
        }
    }

    /// Ends the rename of `row` to `name`, with the cursor on it, or says at the row why `name` was
    /// refused. Returns `false`, and leaves the row as it is, when its input no longer holds that
    /// name.
    pub(crate) fn rename_answered(
        &mut self,
        row: RowItem,
        name: &str,
        answer: Result<(), &str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match row {
            RowItem::WorldBook(id) => {
                self.renamed::<WorldBookSummary>(id, name, answer, window, cx)
            }
            RowItem::SamplingPreset(id) => {
                self.renamed::<SamplingPreset>(id, name, answer, window, cx)
            }
            RowItem::GlobalPreset(kind, id) => with_preset_kind!(kind, T => {
                self.renamed::<PresetEntry<T>>(id, name, answer, window, cx)
            }),
        }
    }

    /// Puts the focus where the cursor is after `item` was deleted: the question that had it gives
    /// it back to the cards or the Macros, which neither an emptied list nor the details view draws.
    pub(crate) fn deleted(&mut self, item: &ItemId, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            ItemId::Macro(_) if self.macros.rows.shown_count() == 0 => {
                self.focus_filter(window, cx);
            }
            ItemId::Card(_) | ItemId::Macro(_) => self.close_detail_view(window, cx),
            ItemId::Row(_) | ItemId::SystemPrompt(_) | ItemId::RegexRule(_) => {}
        }
    }
}
