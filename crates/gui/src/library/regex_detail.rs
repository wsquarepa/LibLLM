//! The selected regex rule's details: its pattern, replacement, scopes, targets and whether it
//! is on, with its actions.

use gpui::{AnyElement, App, Context, Div, SharedString, div, prelude::*};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Icon};
use gpui_kit_assets::IconName;

use super::detail::marked;
use super::regex_list::{scope_label, target_label};
use super::{Layout, Library};
use crate::detail_panel::{self, section_label};
use crate::dialog_controls::{icon_button, labelled_button};
use crate::theme::type_scale::SUPPORTING_SIZE;
use crate::tooltip::tooltipped;

pub const REGEX_EDIT_SELECTOR: &str = "library-regex-edit";
pub const REGEX_DUPLICATE_SELECTOR: &str = "library-regex-duplicate";
pub const REGEX_DELETE_SELECTOR: &str = "library-regex-delete";
const NO_REPLACEMENT: &str = "Nothing: matches are removed";

/// `labels` one to a line, or `none` when there are none.
fn listed<'a>(labels: impl Iterator<Item = &'a str>, none: &'static str, cx: &App) -> Div {
    let labels: Vec<&str> = labels.collect();
    if labels.is_empty() {
        return detail_panel::hint(none, cx);
    }
    div().text_size(SUPPORTING_SIZE).children(
        labels
            .into_iter()
            .map(|label| div().child(label.to_owned())),
    )
}

fn monospace(text: &str, cx: &App) -> Div {
    div()
        .text_size(SUPPORTING_SIZE)
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.to_owned())
}

impl Library {
    /// What the panel holds for the rule at the cursor: its details, and below them its actions.
    /// `None` without a rule there. In the narrow layout, a view of its own, the details start
    /// with Back.
    pub(super) fn regex_detail(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let stored = self.regex.selected()?;
        let id = stored.id;
        let rule = &stored.rule;
        let mut contents = Vec::new();
        if layout == Layout::Narrow {
            contents.push(self.detail_back(cx).into_any_element());
        }
        contents.push(detail_panel::heading(&rule.name).into_any_element());
        contents.push(section_label("PATTERN", cx).into_any_element());
        contents.push(monospace(&rule.pattern, cx).into_any_element());
        contents.push(section_label("REPLACEMENT", cx).into_any_element());
        contents.push(if rule.replacement.is_empty() {
            detail_panel::hint(NO_REPLACEMENT, cx).into_any_element()
        } else {
            monospace(&rule.replacement, cx).into_any_element()
        });
        contents.push(section_label("SCOPES", cx).into_any_element());
        contents.push(
            listed(rule.scopes.iter().copied().map(scope_label), "None", cx).into_any_element(),
        );
        contents.push(section_label("TARGETS", cx).into_any_element());
        contents.push(
            listed(rule.targets.iter().copied().map(target_label), "None", cx).into_any_element(),
        );
        contents.push(section_label("ENABLED", cx).into_any_element());
        contents.push(
            div()
                .text_size(SUPPORTING_SIZE)
                .child(if rule.enabled { "On" } else { "Off" })
                .into_any_element(),
        );

        let edit = labelled_button(
            REGEX_EDIT_SELECTOR,
            Some(IconName::Pencil),
            "Edit\u{2026}",
            None,
        )
        .secondary()
        .on_click(cx.listener(move |library, _, window, cx| {
            library.edit_regex_rule(id, window, cx);
        }));
        let duplicate = icon_button(
            REGEX_DUPLICATE_SELECTOR,
            Icon::new(IconName::Copy).text_color(cx.theme().muted_foreground),
            "Duplicate",
        )
        .secondary()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.duplicate_regex_rule(id, cx);
        }));
        let delete = icon_button(
            REGEX_DELETE_SELECTOR,
            Icon::new(IconName::Trash).text_color(cx.theme().danger),
            "Delete",
        )
        .ghost()
        .on_click(cx.listener(move |library, _, _, cx| {
            library.delete_regex_rule(id, cx);
        }));
        // Delete is held apart from the other actions.
        let actions = detail_panel::footer()
            .child(marked(REGEX_EDIT_SELECTOR, edit))
            .child(tooltipped(
                REGEX_DUPLICATE_SELECTOR,
                Some("Duplicate".into()),
                duplicate,
            ))
            .child(div().flex_1())
            .child(tooltipped(
                REGEX_DELETE_SELECTOR,
                Some("Delete".into()),
                delete,
            ));
        let scroll = SharedString::from(format!("library-regex-scroll-{id}"));
        Some([
            detail_panel::scrolled(scroll, contents).into_any_element(),
            actions.into_any_element(),
        ])
    }
}
