//! What the Library does with the answer to a [`LibraryRequest`](super::request::LibraryRequest):
//! the lists it shows again, and the editor, row or cursor the answer is for.

use gpui::{Context, Window};

use super::character_editor::CharacterEditor;
use super::context_editor::ContextEditor;
use super::editor::EditorId;
use super::instruct_editor::InstructEditor;
use super::items::{Item, ListedMacro};
use super::macro_editor::MacroEditor;
use super::persona_editor::PersonaEditor;
use super::reasoning_editor::ReasoningEditor;
use super::regex_editor::RegexEditor;
use super::request::{Draft, ItemId, Listing};
use super::sampling_editor::SamplingEditor;
use super::system_prompt_editor::SystemPromptEditor;
use super::world_book_editor::WorldBookEditor;
use super::{Kind, Library};

impl Library {
    /// Shows `listing` in place of what its list showed, and keeps the selection.
    pub(crate) fn show(&mut self, listing: Listing, window: &mut Window, cx: &mut Context<Self>) {
        match listing {
            Listing::Cards(entries) => self.load(entries, cx),
            Listing::WorldBooks(listed) => {
                self.relist(Kind::WorldBook, listed, Item::WorldBook, cx);
            }
            Listing::SamplingPresets(listed) => {
                self.relist(Kind::SamplingPreset, listed, Item::SamplingPreset, cx);
            }
            Listing::GlobalPresets(kind, listed) => {
                self.relist(kind.into(), listed, Item::GlobalPreset, cx);
            }
            Listing::SystemPrompts(listed) => {
                self.relist(Kind::SystemPrompt, listed, Item::SystemPrompt, cx);
            }
            Listing::RegexRules(listed) => self.keeping_rule_focus(window, cx, |library, cx| {
                let listed = listed.map(|rules| {
                    let rules = rules.into_iter();
                    rules.map(|rule| library.listed_rule(rule, cx)).collect()
                });
                library.relist(Kind::RegexRule, listed, Item::RegexRule, cx);
            }),
            Listing::Macros(listed) => {
                let item = |stored| Item::Macro(ListedMacro::new(stored));
                self.relist(Kind::Macro, listed, item, cx);
            }
        }
    }

    /// Lists each of `listed` as the `item` it is, or why they could not be read.
    fn relist<T>(
        &mut self,
        kind: Kind,
        listed: anyhow::Result<Vec<T>>,
        item: impl FnMut(T) -> Item,
        cx: &mut Context<Self>,
    ) {
        let items = listed
            .map(|listed| listed.into_iter().map(item).collect())
            .map_err(|error| format!("{error:#}"));
        self.browser.relist(kind, items, cx);
        cx.notify();
    }

    /// Puts the cursor of its list on `item`, while that list is on show.
    pub(crate) fn select_item(
        &mut self,
        item: &ItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = item.row();
        if let ItemId::Card(card) = item {
            self.select_card(card, cx);
        } else if self.browser.get(&row).is_some() {
            self.keeping_rule_focus(window, cx, |library, cx| {
                library.browser.select_id(&row, cx)
            });
            cx.notify();
        }
    }

    /// Says why the last change asked of the list of `kind`, or of its selected row, did nothing,
    /// or, with `None`, clears what was said. Returns `false`, and says nothing, while what would
    /// draw it is off the screen.
    pub(crate) fn show_note(
        &mut self,
        kind: Kind,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if kind != self.browser.kind {
            return false;
        }
        let drawn = self.draws_note();
        let note = note.filter(|_| drawn).map(Into::into);
        match kind {
            Kind::RegexRule => self.regex.error = note,
            _ => self.browser.note = note,
        }
        cx.notify();
        drawn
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
                self.saved::<SystemPromptEditor>(editor, stored, select, window, cx);
            }
            Draft::RegexRule(stored) => {
                self.saved::<RegexEditor>(editor, stored, select, window, cx);
            }
            Draft::Macro(stored) => self.saved::<MacroEditor>(editor, stored, select, window, cx),
        }
    }

    /// Puts the focus where the cursor is after `item` was deleted. The question that had it gives
    /// it back to the cards or the Macros, which neither an emptied list nor the details view
    /// draws. The details of the other kinds go on with the next object, if the list shows one.
    /// Leaves the focus alone once another section, an editor or an import is on show.
    pub(crate) fn deleted(&mut self, item: &ItemId, window: &mut Window, cx: &mut Context<Self>) {
        if item.kind() != self.browser.kind || self.holds_editor_or_import() {
            return;
        }
        match item {
            ItemId::Card(_) => self.close_detail_view(window, cx),
            ItemId::Macro(_) => self.return_to_rows(window, cx),
            ItemId::Row(_) | ItemId::SystemPrompt(_) | ItemId::RegexRule(_) => {
                if !self.has_selection() {
                    self.focus_filter(window, cx);
                }
            }
        }
    }

    /// Focuses the rows the last deletion left, or the filter when it left none.
    pub(crate) fn return_to_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser.selected().is_none() {
            self.focus_filter(window, cx);
        } else {
            self.close_detail_view(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use adamantine_app::characters::{LibraryEntries, LibraryEntry};
    use adamantine_app::data_operation::DataOperations;
    use adamantine_app::settings::Environment;
    use adamantine_core::character::CharacterId;
    use adamantine_core::config::Config;
    use adamantine_core::regex_rules::{RegexRule, StoredRegexRule};
    use gpui::{
        AppContext as _, Entity, InputEvent as _, MouseButton, MouseDownEvent, MouseUpEvent,
        TestAppContext, VisualTestContext, px, size,
    };
    use uuid::Uuid;

    use super::super::regex_list::regex_rule_switch_selector;
    use super::super::{DETAIL_SELECTOR, object_selector};
    use super::*;
    use crate::settings::SettingsStore;

    const WIDE: f32 = 1200.;
    const NARROW: f32 = 600.;

    /// A Library in a window `width` wide, showing `listing` as the objects of `kind`.
    fn library_of(
        cx: &mut TestAppContext,
        width: f32,
        kind: Kind,
        listing: Listing,
    ) -> (Entity<Library>, &mut VisualTestContext) {
        cx.update(gpui_component::init);
        let settings = cx
            .new(|_| SettingsStore::new(Config::default(), Environment::default(), PathBuf::new()));
        let (library, visual) = cx.add_window_view(|window, cx| {
            let mut library = Library::new(DataOperations::default(), settings, window, cx);
            library.switch_kind(kind, window, cx);
            library.show(listing, window, cx);
            library
        });
        visual.simulate_resize(size(px(width), px(800.)));
        (library, visual)
    }

    /// Shows `listing` and then, before the window draws it, clicks with `button` where `selector`
    /// was drawn.
    fn click_as_listed(
        library: &Entity<Library>,
        visual: &mut VisualTestContext,
        listing: Listing,
        button: MouseButton,
        selector: String,
    ) {
        let position = visual
            .debug_bounds(Box::leak(selector.into_boxed_str()))
            .expect("the selector is drawn")
            .center();
        let down = MouseDownEvent {
            button,
            position,
            click_count: 1,
            ..Default::default()
        };
        let up = MouseUpEvent {
            button,
            position,
            click_count: 1,
            ..Default::default()
        };
        visual.update(|window, cx| {
            library.update(cx, |library, cx| library.show(listing, window, cx));
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    fn rules<const N: usize>(names: [&str; N]) -> [StoredRegexRule; N] {
        names.map(|name| StoredRegexRule {
            id: Uuid::new_v4(),
            rule: RegexRule {
                name: name.to_owned(),
                pattern: "a".to_owned(),
                replacement: "b".to_owned(),
                scopes: [].into(),
                targets: [].into(),
                enabled: true,
            },
        })
    }

    fn listed(rules: &[&StoredRegexRule]) -> Listing {
        Listing::RegexRules(Ok(rules.iter().copied().cloned().collect()))
    }

    #[gpui::test]
    fn a_click_on_the_switch_of_a_rule_just_deleted_leaves_the_others_on(cx: &mut TestAppContext) {
        let [a, b] = &rules(["a", "b"]);
        let (library, visual) = library_of(cx, WIDE, Kind::RegexRule, listed(&[a, b]));
        let switch = regex_rule_switch_selector(b.id);

        click_as_listed(&library, visual, listed(&[a]), MouseButton::Left, switch);

        let labels = library.read_with(visual, |library, cx| library.row_labels(cx));
        assert_eq!(labels, ["a, on, No scope for no target"]);
    }

    #[gpui::test]
    fn a_click_on_a_rule_just_deleted_opens_no_other(cx: &mut TestAppContext) {
        let [a, b] = &rules(["a", "b"]);
        let (library, visual) = library_of(cx, NARROW, Kind::RegexRule, listed(&[a, b]));
        let row = object_selector(Kind::RegexRule, b.id);

        click_as_listed(&library, visual, listed(&[a]), MouseButton::Left, row);

        assert_eq!(visual.debug_bounds(DETAIL_SELECTOR), None);
    }

    #[gpui::test]
    fn the_menu_of_a_rule_just_deleted_opens_for_no_other(cx: &mut TestAppContext) {
        let [a, b, c] = &rules(["a", "b", "c"]);
        let (library, visual) = library_of(cx, WIDE, Kind::RegexRule, listed(&[a, b, c]));
        library.update_in(visual, |library, window, cx| {
            library.select_item(&ItemId::RegexRule(c.id), window, cx);
        });
        let row = object_selector(Kind::RegexRule, b.id);

        click_as_listed(&library, visual, listed(&[a, c]), MouseButton::Right, row);

        let selected = library.read_with(visual, |library, _| library.selected_row());
        assert_eq!(selected, Some(c.id));
    }

    fn cards(characters: &[&LibraryEntry<CharacterId>]) -> Listing {
        Listing::Cards(Ok(LibraryEntries {
            characters: characters.iter().copied().cloned().collect(),
            personas: Vec::new(),
        }))
    }

    /// Clicks with `button` on the second of three cards as it is no longer listed, and checks that
    /// this neither selects another nor shows its details or its menu.
    fn assert_a_click_on_a_deleted_card_is_lost(cx: &mut TestAppContext, button: MouseButton) {
        let [a, b, c] = &["a", "b", "c"].map(|name| LibraryEntry {
            id: CharacterId::from_uuid(Uuid::new_v4()),
            name: name.to_owned(),
            chat_count: 0,
            about: None,
            first_message: None,
            picture_key: None,
        });
        let (library, visual) = library_of(cx, NARROW, Kind::Character, cards(&[a, b, c]));
        let card = object_selector(Kind::Character, b.id.uuid());

        click_as_listed(&library, visual, cards(&[a, c]), button, card);

        library.read_with(visual, |library, cx| {
            assert_eq!(library.selected_portrait(), Some(&a.id.clone().into()));
            assert!(!library.browser.menu.read(cx).is_open());
        });
        assert_eq!(visual.debug_bounds(DETAIL_SELECTOR), None);
    }

    #[gpui::test]
    fn a_click_on_a_card_just_deleted_opens_no_other(cx: &mut TestAppContext) {
        assert_a_click_on_a_deleted_card_is_lost(cx, MouseButton::Left);
    }

    #[gpui::test]
    fn the_menu_of_a_card_just_deleted_opens_for_no_other(cx: &mut TestAppContext) {
        assert_a_click_on_a_deleted_card_is_lost(cx, MouseButton::Right);
    }
}
