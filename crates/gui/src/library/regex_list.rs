//! The Regex rules row list: the rules in the order they run, with a filter, a keyboard cursor,
//! an enabled switch and a context menu per row, and above the rows why the last change to them
//! was not stored.

use std::rc::Rc;

use adamantine_core::regex_rules::{RegexRule, Scope, StoredRegexRule, Target};
use gpui::{
    App, Context, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString, Window, div,
    prelude::*, px, size,
};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex, v_virtual_list};
use uuid::Uuid;

use super::row_list::{Row, RowList, menu_item};
use super::{
    DeleteItem, EMPTY_SELECTOR, Layout, Library, LibraryEvent, OpenCard, RegexRequest, RenameItem,
    ShowItemMenu, ToggleItem,
};
use crate::keyboard::{CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem};
use crate::theme;

pub const REGEX_ERROR_SELECTOR: &str = "library-regex-error";

const ROW_HEIGHT: Pixels = px(52.);

/// Names a rule's row so headless tests can find it.
pub fn regex_rule_row_selector(id: Uuid) -> String {
    format!("library-regex-rule-{id}")
}

/// Names a rule's enabled switch so headless tests can find it.
pub fn regex_rule_switch_selector(id: Uuid) -> String {
    format!("library-regex-switch-{id}")
}

pub(super) fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Display => "Display",
        Scope::PromptSend => "Prompt send",
        Scope::PromptRecv => "Prompt receive",
        Scope::Export => "Export",
    }
}

pub(super) fn target_label(target: Target) -> &'static str {
    match target {
        Target::User => "User",
        Target::Assistant => "Assistant",
        Target::System => "System",
        Target::Summary => "Summary",
    }
}

/// `labels` joined by commas, or `none` when there are none.
fn joined<'a>(labels: impl Iterator<Item = &'a str>, none: &'a str) -> String {
    let labels: Vec<&str> = labels.collect();
    if labels.is_empty() {
        none.to_owned()
    } else {
        labels.join(", ")
    }
}

/// The rule's scopes, then its targets: "Display, Prompt receive · Assistant".
pub(super) fn scopes_and_targets(rule: &RegexRule) -> String {
    let scopes = joined(rule.scopes.iter().copied().map(scope_label), "No scope");
    let targets = joined(rule.targets.iter().copied().map(target_label), "No target");
    format!("{scopes} · {targets}")
}

/// A stored rule, with whether its pattern compiles, worked out once as it is listed.
pub(super) struct ListedRule {
    stored: StoredRegexRule,
    valid: bool,
}

impl ListedRule {
    fn new(stored: StoredRegexRule) -> Self {
        let valid = stored.rule.pattern_error().is_none();
        Self { stored, valid }
    }

    /// What a screen reader says for the row: "shout, off, Display · Assistant", ending in
    /// ", invalid pattern" for a pattern that does not compile.
    fn label(&self) -> String {
        let rule = &self.stored.rule;
        let state = if rule.enabled { "on" } else { "off" };
        let invalid = if self.valid { "" } else { ", invalid pattern" };
        format!(
            "{}, {state}, {}{invalid}",
            rule.name,
            scopes_and_targets(rule)
        )
    }
}

impl Row for ListedRule {
    fn id(&self) -> Uuid {
        self.stored.id
    }

    fn name(&self) -> &str {
        &self.stored.rule.name
    }
}

pub(super) struct RegexList {
    pub(super) rows: RowList<ListedRule>,
    /// Why the last change to the rules was not stored.
    error: Option<SharedString>,
}

impl RegexList {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            rows: RowList::new(cx),
            error: None,
        }
    }

    pub(super) fn selected(&self) -> Option<&StoredRegexRule> {
        self.rows.selected().map(|listed| &listed.stored)
    }

    pub(super) fn stored(&self, id: Uuid) -> Option<StoredRegexRule> {
        self.rows.get(id).map(|listed| listed.stored.clone())
    }

    /// The rule's place in the order the rules run, counting from 1, whatever the filter hides.
    fn number_of(&self, id: Uuid) -> Option<usize> {
        let index = self
            .rows
            .all()
            .iter()
            .position(|listed| listed.id() == id)?;
        Some(index + 1)
    }

    /// Closes the row menu and dismisses why the last change failed, as the user moves on.
    pub(super) fn settle(&mut self, cx: &mut App) {
        self.rows.close_menu(cx);
        self.error = None;
    }

    fn set_enabled(&mut self, id: Uuid, enabled: bool) {
        if let Some(listed) = self.rows.get_mut(id) {
            listed.stored.rule.enabled = enabled;
        }
    }
}

impl Library {
    /// The accessible labels of the rows the Regex rules list shows, in order.
    pub fn regex_rule_labels(&self) -> Vec<String> {
        self.regex.rows.shown().map(ListedRule::label).collect()
    }

    pub fn selected_regex_rule(&self) -> Option<Uuid> {
        self.regex.selected().map(|stored| stored.id)
    }

    /// Why the last change to the rules was not stored.
    pub fn regex_rule_error(&self) -> Option<&str> {
        self.regex.error.as_deref()
    }

    /// Shows the stored rules, or why they could not be read, and keeps the selection. If the
    /// selected rule was removed, the cursor stays at its former position, clamped to the list.
    pub(crate) fn show_regex_rules(
        &mut self,
        listed: anyhow::Result<Vec<StoredRegexRule>>,
        cx: &mut Context<Self>,
    ) {
        self.regex.rows.relist(
            listed
                .map(|rules| rules.into_iter().map(ListedRule::new).collect())
                .map_err(|error| format!("{error:#}")),
        );
        cx.notify();
    }

    /// Puts the cursor on the rule, or on the first row when the filter hides it.
    pub(crate) fn select_regex_rule(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.regex.rows.select_id(id);
        cx.notify();
    }

    /// Puts the rule's row back as it was before `request`, which was not stored, and says why
    /// above the list.
    pub(crate) fn regex_change_failed(
        &mut self,
        request: &RegexRequest,
        message: String,
        cx: &mut Context<Self>,
    ) {
        match request {
            RegexRequest::SetEnabled { id, enabled } => {
                self.regex.set_enabled(*id, !enabled);
            }
            RegexRequest::Save(_) => return self.save_refused(message, cx),
            RegexRequest::Duplicate(_) | RegexRequest::Delete { .. } => {}
        }
        self.regex.error = Some(message.into());
        cx.notify();
    }

    pub(super) fn filter_regex_rules(&mut self, query: String, cx: &mut Context<Self>) {
        self.regex.rows.close_menu(cx);
        self.regex.rows.filter(query);
        cx.notify();
    }

    fn move_regex_cursor(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        if self.regex.rows.step(direction).is_some() {
            cx.notify();
        }
    }

    /// Enter on the list shows the details where they are not already on screen.
    fn open_regex_row(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if layout == Layout::Narrow && self.regex.selected().is_some() {
            self.detail_view = true;
            window.focus(&self.back_focus, cx);
            cx.notify();
        }
    }

    fn click_regex_rule(
        &mut self,
        id: Uuid,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_regex_rule(id, cx);
        window.focus(&self.regex.rows.focus, cx);
        self.open_regex_row(layout, window, cx);
    }

    /// Asks for a change to the rules, dismissing why the last one failed.
    fn request_regex_change(&mut self, request: RegexRequest, cx: &mut Context<Self>) {
        self.regex.error = None;
        cx.emit(LibraryEvent::RegexRule(request));
        cx.notify();
    }

    /// Shows the rule turned on or off at once, and asks for that to be stored.
    fn set_regex_rule_enabled(&mut self, id: Uuid, enabled: bool, cx: &mut Context<Self>) {
        self.regex.set_enabled(id, enabled);
        self.request_regex_change(RegexRequest::SetEnabled { id, enabled }, cx);
    }

    fn toggle_regex_rule(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(listed) = self.regex.rows.get(id) {
            let enabled = !listed.stored.rule.enabled;
            self.set_regex_rule_enabled(id, enabled, cx);
        }
    }

    pub(super) fn duplicate_regex_rule(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.request_regex_change(RegexRequest::Duplicate(id), cx);
    }

    pub(super) fn delete_regex_rule(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let (Some(number), Some(listed)) = (self.regex.number_of(id), self.regex.rows.get(id))
        else {
            return;
        };
        let name = listed.stored.rule.name.clone();
        self.request_regex_change(RegexRequest::Delete { id, number, name }, cx);
    }

    fn show_regex_menu(
        &mut self,
        id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.regex.rows.close_menu(cx);
        self.select_regex_rule(id, cx);
        window.focus(&self.regex.rows.focus, cx);
        let library = cx.weak_entity();
        let items = vec![
            menu_item(&library, id, "Edit\u{2026}", |library, id, window, cx| {
                library.edit_regex_rule(id, window, cx);
            }),
            menu_item(&library, id, "Duplicate", |library, id, _, cx| {
                library.duplicate_regex_rule(id, cx);
            }),
            menu_item(&library, id, "Delete", |library, id, _, cx| {
                library.delete_regex_rule(id, cx);
            }),
        ];
        self.regex.rows.open_menu(id, position, items, window, cx);
        cx.notify();
    }

    pub(super) fn regex_list(
        &self,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = self.regex.rows.shown_count();
        let list = v_flex()
            .id("library-regex-list")
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.regex.rows.focus.clone().tab_stop(count > 0))
            .role(Role::ListBox)
            .aria_label(self.kind.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|library, _: &PreviousItem, _, cx| {
                library.move_regex_cursor(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, _, cx| {
                library.move_regex_cursor(CursorDirection::Next, cx);
            }))
            .on_action(cx.listener(move |library, _: &OpenCard, window, cx| {
                library.open_regex_row(layout, window, cx);
            }))
            .on_action(cx.listener(|library, _: &ToggleItem, _, cx| {
                if let Some(id) = library.selected_regex_rule() {
                    library.toggle_regex_rule(id, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &RenameItem, window, cx| {
                if let Some(id) = library.selected_regex_rule() {
                    library.edit_regex_rule(id, window, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &DeleteItem, _, cx| {
                if let Some(id) = library.selected_regex_rule() {
                    library.delete_regex_rule(id, cx);
                }
            }))
            .on_action(cx.listener(|library, _: &ShowItemMenu, window, cx| {
                if let Some(position) = library.regex.rows.cursor
                    && let Some(id) = library.selected_regex_rule()
                {
                    let at = library.regex.rows.menu_position(position, |_| ROW_HEIGHT);
                    library.show_regex_menu(id, at, window, cx);
                }
            }));
        let list = match self.regex.rows.status("regex rules") {
            Some(status) => list.child(
                div()
                    .debug_selector(|| EMPTY_SELECTOR.to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            ),
            None => list.child(self.regex_rows(count, width, layout, cx)),
        };
        // The error stands above the list box rather than in it, which holds only rows.
        v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .when_some(self.regex.error.clone(), |column, error| {
                column.child(
                    div()
                        .id(REGEX_ERROR_SELECTOR)
                        .debug_selector(|| REGEX_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(list)
    }

    fn regex_rows(
        &self,
        count: usize,
        width: Pixels,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let sizes = (0..count).map(|_| size(width, ROW_HEIGHT)).collect();
        v_virtual_list(
            cx.entity(),
            "library-regex-rows",
            Rc::new(sizes),
            move |library, visible, _, cx| {
                visible
                    .filter_map(|position| library.regex_row(position, layout, cx))
                    .collect()
            },
        )
        .track_scroll(&self.regex.rows.scroll)
    }

    fn regex_row(
        &self,
        position: usize,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let listed = self.regex.rows.at(position)?;
        let rule = &listed.stored.rule;
        let id = listed.stored.id;
        let selected = self.regex.rows.cursor == Some(position);
        let selector = regex_rule_row_selector(id);
        let switch_selector = regex_rule_switch_selector(id);
        let switch = Switch::new(SharedString::from(switch_selector.clone()))
            .checked(rule.enabled)
            .tab_stop(false)
            .accessibility_label(format!("{} enabled", rule.name))
            .on_click(cx.listener(move |library, enabled: &bool, window, cx| {
                // The row's own click would otherwise follow, which in the narrow layout leaves
                // the list for the details.
                cx.stop_propagation();
                library.select_regex_rule(id, cx);
                window.focus(&library.regex.rows.focus, cx);
                library.set_regex_rule_enabled(id, *enabled, cx);
            }));
        let switch = div().debug_selector(move || switch_selector).child(switch);
        let invalid = (!listed.valid).then(|| {
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().danger)
                .child("Invalid")
        });
        Some(
            h_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::ListBoxOption)
                .aria_label(listed.label())
                .aria_selected(selected)
                .w_full()
                .h(ROW_HEIGHT)
                .px_2()
                .gap_3()
                .rounded(cx.theme().radius)
                .cursor_pointer()
                .map(|row| theme::focus_ring(row, selected, cx))
                .when(selected, |row| row.bg(cx.theme().accent))
                .hover(|row| row.bg(cx.theme().accent))
                .child(switch)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(rule.name.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(scopes_and_targets(rule)),
                        ),
                )
                .children(invalid)
                .on_click(cx.listener(move |library, _, window, cx| {
                    library.click_regex_rule(id, layout, window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                        // The list would otherwise take the focus back from the menu, as it
                        // does on any press inside it.
                        window.prevent_default();
                        cx.stop_propagation();
                        library.show_regex_menu(id, event.position, window, cx);
                    }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn rule(scopes: &[Scope], targets: &[Target]) -> RegexRule {
        RegexRule {
            name: "rule".to_owned(),
            pattern: "a".to_owned(),
            replacement: "b".to_owned(),
            scopes: BTreeSet::from_iter(scopes.iter().copied()),
            targets: BTreeSet::from_iter(targets.iter().copied()),
            enabled: true,
        }
    }

    #[test]
    fn a_rule_is_summed_up_by_its_scopes_then_its_targets_in_their_fixed_order() {
        assert_eq!(
            scopes_and_targets(&rule(
                &[Scope::Export, Scope::Display, Scope::PromptRecv],
                &[Target::Summary, Target::User],
            )),
            "Display, Prompt receive, Export · User, Summary"
        );
        assert_eq!(scopes_and_targets(&rule(&[], &[])), "No scope · No target");
    }
}
