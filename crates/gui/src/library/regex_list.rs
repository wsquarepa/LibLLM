//! The Regex rules row list: the rules in the order they run, with a filter, a keyboard cursor,
//! an enabled switch, a context menu and a drag handle per row, and above the rows why the last
//! change to them was not stored.

use adamantine_core::regex_rules::{RegexRule, Scope, StoredRegexRule, Target};
use gpui::{
    App, Context, Entity, FocusHandle, MouseButton, MouseDownEvent, Pixels, Point, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use uuid::Uuid;

use super::row_list::{Row, RowList, menu_item};
use super::{
    DeleteItem, EMPTY_SELECTOR, Layout, Library, LibraryEvent, OpenCard, RegexRequest, RenameItem,
    ShowItemMenu, ToggleItem,
};
use crate::keyboard::{CursorDirection, LIBRARY_LIST_CONTEXT, NextItem, PreviousItem};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow, RowMoved};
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

/// A stored rule, with whether its pattern compiles, worked out once as it is listed, and the
/// focus of its row, which stays with the rule as it is listed again or moved.
pub(super) struct ListedRule {
    stored: StoredRegexRule,
    valid: bool,
    focus: FocusHandle,
}

impl ListedRule {
    fn new(stored: StoredRegexRule, focus: FocusHandle) -> Self {
        let valid = stored.rule.pattern_error().is_none();
        Self {
            stored,
            valid,
            focus,
        }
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
    order: Entity<OrderedList>,
    _moves: Subscription,
}

impl RegexList {
    pub(super) fn new(cx: &mut Context<Library>) -> Self {
        let order = cx.new(|_| OrderedList::default());
        let moves = cx.subscribe(&order, |library, _, moved: &RowMoved, cx| {
            library.move_regex_rule(*moved, cx);
        });
        Self {
            rows: RowList::new(cx),
            error: None,
            order,
            _moves: moves,
        }
    }

    /// What holds the focus while it is in the list: the cursor's row, or the list itself when
    /// it shows no rows.
    pub(super) fn focus(&self) -> &FocusHandle {
        self.rows
            .selected()
            .map_or(&self.rows.focus, |listed| &listed.focus)
    }

    /// Rows move only while the filter shows every rule.
    fn filtering(&self) -> Filtering {
        if self.rows.count() == Some(self.rows.shown_count()) {
            Filtering::ShowsAll
        } else {
            Filtering::HidesRows
        }
    }

    fn reveal_cursor(&self) {
        if let Some(position) = self.rows.cursor {
            self.rows.scroll.base_handle().scroll_to_item(position);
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
    /// A focus in the list goes to the cursor's row, since the row it was on may be gone, or the
    /// list held it while it had no rows.
    pub(crate) fn show_regex_rules(
        &mut self,
        listed: anyhow::Result<Vec<StoredRegexRule>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let held = self.regex.rows.focus.contains_focused(window, cx);
        let listed = listed.map(|rules| {
            rules
                .into_iter()
                .map(|stored| {
                    let focus = self
                        .regex
                        .rows
                        .get(stored.id)
                        .map_or_else(|| cx.focus_handle(), |listed| listed.focus.clone());
                    ListedRule::new(stored, focus)
                })
                .collect()
        });
        self.regex
            .rows
            .relist(listed.map_err(|error| format!("{error:#}")));
        if held {
            window.focus(self.regex.focus(), cx);
        }
        cx.notify();
    }

    /// Puts the cursor on the rule, or on the first row when the filter hides it, taking the
    /// focus along if it was in the list.
    pub(crate) fn select_regex_rule(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let held = self.regex.rows.focus.contains_focused(window, cx);
        self.regex.rows.select_id(id);
        self.regex.reveal_cursor();
        if held {
            window.focus(self.regex.focus(), cx);
        }
        cx.notify();
    }

    /// Puts the rule's row back as it was before `request`, which was not stored, and says why
    /// above the list, or inside the open editor for a Save. A move is undone by reading the
    /// rules again, and its announcement is withdrawn.
    pub(crate) fn regex_change_failed(
        &mut self,
        request: &RegexRequest,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            RegexRequest::SetEnabled { id, enabled } => {
                self.regex.set_enabled(*id, !enabled);
            }
            RegexRequest::Move { .. } => {
                self.regex
                    .order
                    .update(cx, |order, cx| order.clear_status(cx));
            }
            RegexRequest::Save(_) if self.awaits_save() => {
                return self.draft_save_failed(message, window, cx);
            }
            RegexRequest::Save(_) => {}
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

    fn move_regex_cursor(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.regex.rows.step(direction).is_some() {
            self.regex.reveal_cursor();
            window.focus(self.regex.focus(), cx);
            cx.notify();
        }
    }

    /// Puts the cursor on the row a press inside the list focused, such as one on its drag
    /// handle, and keeps the focus on the cursor's row after a press between the rows, so that
    /// the keys act on the row that shows the focus. Runs before the list would take the focus
    /// itself for a press between the rows.
    fn follow_regex_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .regex
            .rows
            .all()
            .iter()
            .find_map(|listed| listed.focus.is_focused(window).then_some(listed.stored.id));
        match focused {
            Some(id) => {
                if self.regex.rows.select_id(id) {
                    cx.notify();
                }
            }
            None => {
                window.prevent_default();
                window.focus(self.regex.focus(), cx);
            }
        }
    }

    /// Shows the rule at `from` moved to `to` at once, with the cursor on it, and asks for that
    /// to be stored.
    fn move_regex_rule(&mut self, RowMoved(from, to): RowMoved, cx: &mut Context<Self>) {
        let Some(id) = self.regex.rows.all().get(from).map(Row::id) else {
            return;
        };
        self.regex.rows.reorder(from, to);
        self.regex.rows.select_id(id);
        self.regex.reveal_cursor();
        self.request_regex_change(RegexRequest::Move { id, to }, cx);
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
        self.select_regex_rule(id, window, cx);
        window.focus(self.regex.focus(), cx);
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
        self.select_regex_rule(id, window, cx);
        window.focus(self.regex.focus(), cx);
        let item = menu_item(id, cx);
        let items = vec![
            item("Edit\u{2026}", |library, id, window, cx| {
                library.edit_regex_rule(id, window, cx);
            }),
            item("Duplicate", |library, id, _, cx| {
                library.duplicate_regex_rule(id, cx);
            }),
            item("Delete", |library, id, _, cx| {
                library.delete_regex_rule(id, cx);
            }),
        ];
        self.regex.rows.open_menu(id, position, items, window, cx);
        cx.notify();
    }

    pub(super) fn regex_list(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        // The rows, not the list, are its tab stops.
        let list = v_flex()
            .id("library-regex-list")
            .key_context(LIBRARY_LIST_CONTEXT)
            .track_focus(&self.regex.rows.focus)
            .role(Role::Group)
            .aria_label(self.kind.label())
            .w_full()
            .flex_1()
            .min_h_0()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|library, _: &MouseDownEvent, window, cx| {
                    library.follow_regex_focus(window, cx);
                }),
            )
            .on_action(cx.listener(|library, _: &PreviousItem, window, cx| {
                library.move_regex_cursor(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|library, _: &NextItem, window, cx| {
                library.move_regex_cursor(CursorDirection::Next, window, cx);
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
                    let scroll = library.regex.rows.scroll.base_handle();
                    let at = library.regex.rows.menu_position(position, |row| {
                        scroll
                            .bounds_for_item(row)
                            .map_or(ROW_HEIGHT, |bounds| bounds.size.height)
                    });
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
            None => list.child(self.regex_rows(layout, cx)),
        };
        // The error stands above the list rather than in it, which holds only rows.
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

    fn regex_rows(&self, layout: Layout, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<_> = self
            .regex
            .rows
            .shown()
            .enumerate()
            .map(|(position, listed)| {
                let selected = self.regex.rows.cursor == Some(position);
                OrderedRow {
                    focus: listed.focus.clone().tab_stop(selected),
                    label: listed.label().into(),
                    selected,
                    content: self.regex_row(listed, selected, layout, cx),
                }
            })
            .collect();
        OrderedList::render(
            &self.regex.order,
            rows,
            self.regex.filtering(),
            self.regex.rows.scroll.base_handle(),
            cx,
        )
    }

    fn regex_row(
        &self,
        listed: &ListedRule,
        selected: bool,
        layout: Layout,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let rule = &listed.stored.rule;
        let id = listed.stored.id;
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
                library.select_regex_rule(id, window, cx);
                window.focus(library.regex.focus(), cx);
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
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_1()
            .min_w_0()
            .h(ROW_HEIGHT)
            .px_2()
            .gap_3()
            .rounded(cx.theme().radius)
            .cursor_pointer()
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
