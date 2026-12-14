//! What the detail panel says about the row at the cursor, under its name and above the buttons of
//! its actions.

use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::worldbooks::WorldBookSummary;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::text::error_chain;
use gpui::{AnyElement, App, Context, Div, Entity, Role, Window, div, prelude::*, px};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use uuid::Uuid;

use super::detail::marked;
use super::editor::editor_error;
use super::items::{Item, entry_count, kept_reason};
use super::regex_list::{scope_label, target_label};
use super::request::LibraryRequest;
use super::theme_list::{COLOUR_LABELS, ListedTheme, swatch};
use super::turn_prompt_preview::TurnPromptPreviewPane;
use super::{Library, usage_label};
use crate::detail_panel::{self, section_label};
use crate::theme::mode_label;
use crate::theme::type_scale::SUPPORTING_SIZE;

pub const WORLD_BOOK_GLOBAL_SELECTOR: &str = "library-world-book-global";
pub const WORLD_BOOK_NOTE_SELECTOR: &str = "library-world-book-note";
pub const GLOBAL_PRESET_BADGES_SELECTOR: &str = "library-global-preset-badges";

const NO_REPLACEMENT: &str = "Nothing: matches are removed";

fn counts_line(book: &WorldBookSummary) -> String {
    format!("{}, {} enabled", entry_count(book.entries), book.enabled)
}

fn switch_label(book: &WorldBookSummary) -> String {
    format!("Attach {} to every session", book.name)
}

/// `labels` one to a line, or a line for none.
fn lines<'a>(labels: impl Iterator<Item = &'a str>, cx: &App) -> Div {
    let labels: Vec<_> = labels.map(|label| div().child(label.to_owned())).collect();
    if labels.is_empty() {
        return detail_panel::hint("None", cx);
    }
    div().text_size(SUPPORTING_SIZE).children(labels)
}

fn monospace(text: &str, cx: &App) -> Div {
    div()
        .text_size(SUPPORTING_SIZE)
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.to_owned())
}

fn rule_details(rule: &RegexRule, cx: &App) -> Vec<AnyElement> {
    let replacement = if rule.replacement.is_empty() {
        detail_panel::hint(NO_REPLACEMENT, cx)
    } else {
        monospace(&rule.replacement, cx)
    };
    let enabled = div()
        .text_size(SUPPORTING_SIZE)
        .child(if rule.enabled { "On" } else { "Off" });
    [
        ("PATTERN", monospace(&rule.pattern, cx)),
        ("REPLACEMENT", replacement),
        (
            "SCOPES",
            lines(rule.scopes.iter().copied().map(scope_label), cx),
        ),
        (
            "TARGETS",
            lines(rule.targets.iter().copied().map(target_label), cx),
        ),
        ("ENABLED", enabled),
    ]
    .into_iter()
    .flat_map(|(label, contents)| [section_label(label, cx), contents])
    .map(IntoElement::into_any_element)
    .collect()
}

fn theme_details(theme: &ListedTheme, cx: &App) -> Vec<AnyElement> {
    match theme {
        ListedTheme::Valid { preview, .. } => {
            let colours = COLOUR_LABELS.into_iter().zip(preview.swatches());
            let colours = colours.map(|(label, colour)| {
                let selector = format!("library-theme-preview-{}", label.to_lowercase());
                v_flex()
                    .gap_1()
                    .child(detail_panel::hint(label, cx))
                    .child(swatch(selector, label, colour, cx).w_full().h(px(32.)))
            });
            std::iter::once(detail_panel::hint(mode_label(preview.mode), cx))
                .chain(colours)
                .map(IntoElement::into_any_element)
                .collect()
        }
        ListedTheme::Invalid { error, .. } => vec![
            div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error_chain(error.as_ref()))
                .into_any_element(),
        ],
    }
}

impl Library {
    /// What the panel says about the World book at the cursor: its entry counts, how many sessions
    /// use it and the accessible label of its switch.
    pub fn world_book_details(&self) -> Option<[String; 3]> {
        match self.browser.selected()? {
            Item::WorldBook(book) => Some([
                counts_line(book),
                usage_label(book.chats),
                switch_label(book),
            ]),
            _ => None,
        }
    }

    /// The preview the details of an instruct, context or reasoning preset show.
    pub fn detail_preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.detail_preview
    }

    /// Renders the instruct, context or reasoning preset at the cursor for the sample conversation.
    /// The preview is left as it is while an editor or an import is open.
    pub(super) fn preview_selected_preset(&mut self, cx: &mut Context<Self>) {
        if self.holds_editor_or_import() {
            return;
        }
        let Some(Item::GlobalPreset(entry)) = self.browser.selected() else {
            return;
        };
        let (id, preset) = (entry.id, entry.preset.clone());
        let moved = self.previewed_preset.replace(id) != Some(id);
        self.detail_preview.update(cx, |preview, cx| {
            if moved {
                preview.select_draft(preset, cx);
            } else {
                preview.set_draft(preset, cx);
            }
        });
    }

    /// Asks for the book `id` to be attached to every session, or not, dismissing why the last
    /// change asked of it failed.
    fn set_world_book_global(&mut self, id: Uuid, global: bool, cx: &mut Context<Self>) {
        self.browser.note = None;
        cx.emit(LibraryRequest::SetGlobal { id, global }.into());
        cx.notify();
    }

    /// The details of `item`.
    pub(super) fn item_details(
        &self,
        item: &Item,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let kept = kept_reason(item).map(|reason| detail_panel::hint(reason, cx));
        match item {
            Item::WorldBook(book) => self.world_book_contents(book, cx),
            Item::SamplingPreset(preset) => {
                let parameters = Parameter::ALL.map(|parameter| {
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_2()
                        .text_size(SUPPORTING_SIZE)
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(parameter.label()),
                        )
                        .child(parameter.shown(&preset.params))
                });
                std::iter::once(section_label("PARAMETERS", cx))
                    .chain(parameters)
                    .chain(kept)
                    .map(IntoElement::into_any_element)
                    .collect()
            }
            Item::GlobalPreset(entry) => {
                let badges = Some(self.badges(entry, cx)).filter(|badges| !badges.is_empty());
                let badges = badges.map(|badges| {
                    marked(
                        GLOBAL_PRESET_BADGES_SELECTOR,
                        detail_panel::hint(badges, cx),
                    )
                });
                badges
                    .into_iter()
                    .chain(kept)
                    .map(IntoElement::into_any_element)
                    .chain([self.detail_preview.clone().into_any_element()])
                    .collect()
            }
            Item::SystemPrompt(entry) => vec![
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(usage_label(entry.usage))
                    .into_any_element(),
                self.item_text("No body", window, cx).into_any_element(),
            ],
            Item::RegexRule(listed) => rule_details(&listed.stored.rule, cx),
            Item::Macro(listed) => {
                let template = self.item_text("No template", window, cx);
                let error = listed.error.as_ref().map(|error| error.to_string().into());
                let error = editor_error("library-macro-template-error", error, cx);
                [
                    section_label("TEMPLATE", cx),
                    marked("library-macro-template", template),
                ]
                .map(IntoElement::into_any_element)
                .into_iter()
                .chain(error.map(IntoElement::into_any_element))
                .collect()
            }
            Item::Theme(theme) => theme_details(theme, cx),
        }
    }

    /// The markdown of the row at the cursor, or `missing` when it holds none.
    fn item_text(&self, missing: &'static str, window: &Window, cx: &Context<Self>) -> Div {
        let text = self.browser.text.as_ref();
        detail_panel::body_text(text, missing, &self.code_copy(cx), window, cx)
    }

    fn world_book_contents(&self, book: &WorldBookSummary, cx: &Context<Self>) -> Vec<AnyElement> {
        let id = book.id;
        let switch = Switch::new("library-world-book-global-switch")
            .checked(book.global)
            .label("Attach to every session")
            .accessibility_label(switch_label(book))
            .on_click(cx.listener(move |library, checked: &bool, _, cx| {
                library.set_world_book_global(id, *checked, cx);
            }));
        let note = self.browser.note.clone().map(|note| {
            div()
                .id("library-world-book-note")
                .debug_selector(|| WORLD_BOOK_NOTE_SELECTOR.to_owned())
                .role(Role::Alert)
                .text_size(SUPPORTING_SIZE)
                .text_color(cx.theme().danger)
                .child(note)
        });
        [
            detail_panel::hint(counts_line(book), cx),
            detail_panel::hint(usage_label(book.chats), cx),
            marked(WORLD_BOOK_GLOBAL_SELECTOR, switch),
        ]
        .map(IntoElement::into_any_element)
        .into_iter()
        .chain(note.map(IntoElement::into_any_element))
        .collect()
    }
}
