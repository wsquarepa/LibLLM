//! The Regex rules of the Library's list: the rules in the order they run, with an enabled switch
//! and a drag handle per row, and above the rows why the last change to them was not stored.

use adamantine_core::regex_rules::{RegexRule, Scope, StoredRegexRule, Target};
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, MouseButton,
    MouseDownEvent, Role, SharedString, Stateful, Subscription, Window, div, prelude::*,
};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use uuid::Uuid;

use super::browser::Browser;
use super::items::{Item, ROW_HEIGHT, RowId};
use super::row_list::invalid_mark;
use super::{Kind, Layout, Library, LibraryRequest, ToggleItem, object_selector};
use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::ordered_list::{Filtering, OrderedList, OrderedRow, RowMoved};

pub const REGEX_ERROR_SELECTOR: &str = "library-regex-error";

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
    pub(super) stored: StoredRegexRule,
    pub(super) valid: bool,
    pub(super) focus: FocusHandle,
}

impl ListedRule {
    /// What a screen reader says for the row: "shout, off, Display · Assistant", ending in
    /// ", invalid pattern" for a pattern that does not compile.
    pub(super) fn label(&self) -> String {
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

/// What the list of rules has beside its rows.
pub(super) struct RegexList {
    /// Why the last change to the rules was not stored.
    pub(super) error: Option<SharedString>,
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
            error: None,
            order,
            _moves: moves,
        }
    }
}

impl Browser {
    fn rules(&self) -> impl Iterator<Item = &ListedRule> {
        self.all().iter().filter_map(|item| match item {
            Item::RegexRule(listed) => Some(listed),
            _ => None,
        })
    }
}

impl Library {
    /// Why the last change to the rules was not stored.
    pub(super) fn regex_rule_error(&self) -> Option<&str> {
        self.regex.error.as_deref()
    }

    /// `stored` as a row, with the focus of the row it already has.
    pub(super) fn listed_rule(&self, stored: StoredRegexRule, cx: &Context<Self>) -> ListedRule {
        let rules = self.browser.stored(Kind::RegexRule).unwrap_or_default();
        let focus = rules.iter().find_map(|item| match item {
            Item::RegexRule(listed) if listed.stored.id == stored.id => Some(listed.focus.clone()),
            _ => None,
        });
        ListedRule {
            valid: stored.rule.pattern_error().is_none(),
            focus: focus.unwrap_or_else(|| cx.focus_handle()),
            stored,
        }
    }

    /// Runs `change` and then moves the focus, if it was in the list of rules, to the cursor's row,
    /// since the row it was on may be gone, or the list held it while it had no rows.
    pub(super) fn keeping_rule_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        let held =
            self.browser.kind == Kind::RegexRule && self.browser.focus.contains_focused(window, cx);
        change(self, cx);
        if held {
            window.focus(self.browser.row_focus(), cx);
        }
    }

    /// Says above the list why `request` was not stored, and withdraws the announcement of a
    /// move. The list is put right by [`Self::show`].
    pub(crate) fn regex_change_failed(
        &mut self,
        request: &LibraryRequest,
        message: String,
        cx: &mut Context<Self>,
    ) {
        if let LibraryRequest::MoveRule { .. } = request {
            self.regex
                .order
                .update(cx, |order, cx| order.clear_status(cx));
        }
        self.regex.error = Some(message.into());
        cx.notify();
    }

    /// Puts the cursor on the row a press inside the list focused, such as one on its drag
    /// handle, and keeps the focus on the cursor's row after a press between the rows, so that
    /// the keys act on the row that shows the focus. Runs before the list would take the focus
    /// itself for a press between the rows.
    fn follow_regex_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .browser
            .rules()
            .find(|listed| listed.focus.is_focused(window))
            .map(|listed| RowId::Object(listed.stored.id));
        match focused {
            Some(id) => {
                self.browser.select_id(&id, cx);
                cx.notify();
            }
            None => {
                window.prevent_default();
                window.focus(self.browser.row_focus(), cx);
            }
        }
    }

    /// Shows the rule at `from` moved to `to` at once, with the cursor on it, and asks for that
    /// to be stored.
    fn move_regex_rule(&mut self, RowMoved(from, to): RowMoved, cx: &mut Context<Self>) {
        if !self.browser.reorder(from, to, cx) {
            return;
        }
        let mut moved = self.browser.rules().map(|listed| listed.stored.id).skip(to);
        let Some(id) = moved.next() else {
            return;
        };
        let followers = moved.collect();
        self.request_regex_change(LibraryRequest::MoveRule { id, followers }, cx);
    }

    /// Asks for a change to the rules, dismissing why the last one failed.
    pub(super) fn request_regex_change(&mut self, request: LibraryRequest, cx: &mut Context<Self>) {
        self.regex.error = None;
        cx.emit(request.into());
        cx.notify();
    }

    /// Shows the rule at the cursor turned on or off at once, and asks for that to be stored.
    fn toggle_regex_rule(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.browser.selected().map(Item::id) else {
            return;
        };
        if let Some(Item::RegexRule(listed)) = self.browser.get_mut(&id) {
            let rule = &mut listed.stored.rule;
            rule.enabled = !rule.enabled;
            let request = LibraryRequest::SetRuleEnabled {
                id: listed.stored.id,
                enabled: rule.enabled,
            };
            self.request_regex_change(request, cx);
        }
    }

    /// `list`, the list box of the rows, as the group that holds `rows`, the rules or what stands
    /// in their place, with room above for why the last change failed.
    pub(super) fn regex_list(
        &self,
        list: Stateful<Div>,
        rows: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let list = list
            .role(Role::Group)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|library, _: &MouseDownEvent, window, cx| {
                    library.follow_regex_focus(window, cx);
                }),
            )
            .on_action(cx.listener(|library, _: &ToggleItem, _, cx| {
                library.toggle_regex_rule(cx);
            }))
            .child(rows);
        // The error stands above the list rather than in it, which holds only rows.
        v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(kept_line(self.regex.error.clone().map(|error| {
                feedback_line(REGEX_ERROR_SELECTOR, "Regex rules", error, Tone::Failed, cx)
            })))
            .child(list)
            .into_any_element()
    }

    pub(super) fn regex_rows(&self, layout: Layout, cx: &Context<Self>) -> AnyElement {
        let rows: Vec<_> = self
            .browser
            .shown()
            .enumerate()
            .filter_map(|(position, item)| match item {
                Item::RegexRule(listed) => Some((position, listed)),
                _ => None,
            })
            .map(|(position, listed)| {
                let selected = self.browser.cursor() == Some(position);
                OrderedRow {
                    focus: listed.focus.clone().tab_stop(selected),
                    label: listed.label().into(),
                    selected,
                    content: self.regex_row(listed, selected, layout, cx),
                }
            })
            .collect();
        // Rows move only while the filter shows every rule.
        let filtering = if rows.len() == self.browser.all().len() {
            Filtering::ShowsAll
        } else {
            Filtering::HidesRows
        };
        let scroll = self.browser.scroll.base_handle();
        OrderedList::render(&self.regex.order, rows, filtering, scroll, cx).into_any_element()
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
        let row = RowId::Object(id);
        let pressed = row.clone();
        let selector = object_selector(Kind::RegexRule, id);
        let switch_selector = regex_rule_switch_selector(id);
        let switch = Switch::new(SharedString::from(switch_selector.clone()))
            .checked(rule.enabled)
            .tab_stop(false)
            .accessibility_label(format!("{} enabled", rule.name))
            .on_click(cx.listener(move |library, _: &bool, window, cx| {
                // The row's own click would otherwise follow, which in the narrow layout leaves
                // the list for the details.
                cx.stop_propagation();
                if library.browser.select_clicked(&RowId::Object(id), cx) {
                    window.focus(library.browser.row_focus(), cx);
                    library.toggle_regex_rule(cx);
                }
            }));
        let switch = div().debug_selector(move || switch_selector).child(switch);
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
            .children((!listed.valid).then(|| invalid_mark(cx)))
            .on_click(cx.listener(move |library, event: &ClickEvent, window, cx| {
                library.click_row(&row, event.click_count(), layout, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |library, event: &MouseDownEvent, window, cx| {
                    // The list would otherwise take the focus back from the menu, as it
                    // does on any press inside it.
                    window.prevent_default();
                    cx.stop_propagation();
                    library.show_row_menu(pressed.clone(), event.position, window, cx);
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use adamantine_app::data_operation::DataOperations;
    use adamantine_app::settings::Environment;
    use adamantine_core::config::Config;
    use gpui::{InputEvent as _, MouseUpEvent, TestAppContext, VisualTestContext, px, size};

    use super::super::request::Listing;
    use super::*;
    use crate::settings::SettingsStore;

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

    /// A Library in a window `width` wide, on the rules "a" and "b", which are both on.
    fn library_of_two_rules(
        cx: &mut TestAppContext,
        width: f32,
    ) -> (
        Entity<Library>,
        &mut VisualTestContext,
        [StoredRegexRule; 2],
    ) {
        cx.update(gpui_component::init);
        let rules = ["a", "b"].map(|name| StoredRegexRule {
            id: Uuid::new_v4(),
            rule: RegexRule {
                name: name.to_owned(),
                ..rule(&[], &[])
            },
        });
        let settings = cx
            .new(|_| SettingsStore::new(Config::default(), Environment::default(), PathBuf::new()));
        let (library, visual) = cx.add_window_view(|window, cx| {
            let mut library = Library::new(DataOperations::default(), settings, window, cx);
            library.switch_kind(Kind::RegexRule, window, cx);
            library.show(Listing::RegexRules(Ok(rules.to_vec())), window, cx);
            library
        });
        visual.simulate_resize(size(px(width), px(800.)));
        (library, visual, rules)
    }

    /// Lists `rules` and then, before the window draws them, clicks where `selector` was drawn.
    fn click_as_listed(
        library: &Entity<Library>,
        visual: &mut VisualTestContext,
        rules: &[StoredRegexRule],
        selector: String,
        click_count: usize,
    ) {
        let position = visual
            .debug_bounds(Box::leak(selector.into_boxed_str()))
            .expect("the row is drawn")
            .center();
        let down = MouseDownEvent {
            position,
            click_count,
            ..Default::default()
        };
        let up = MouseUpEvent {
            position,
            click_count,
            ..Default::default()
        };
        visual.update(|window, cx| {
            library.update(cx, |library, cx| {
                library.show(Listing::RegexRules(Ok(rules.to_vec())), window, cx);
            });
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    #[gpui::test]
    fn a_click_on_the_switch_of_a_rule_just_deleted_leaves_the_others_on(cx: &mut TestAppContext) {
        let (library, visual, [a, b]) = library_of_two_rules(cx, 1200.);
        let switch = regex_rule_switch_selector(b.id);

        click_as_listed(&library, visual, &[a], switch, 1);

        let labels = library.read_with(visual, |library, cx| library.row_labels(cx));
        assert_eq!(labels, ["a, on, No scope · No target"]);
    }

    #[gpui::test]
    fn a_click_on_a_rule_just_deleted_opens_no_other(cx: &mut TestAppContext) {
        let (library, visual, [a, b]) = library_of_two_rules(cx, 600.);
        let row = object_selector(Kind::RegexRule, b.id);

        click_as_listed(&library, visual, &[a], row, 1);

        assert_eq!(visual.debug_bounds(super::super::DETAIL_SELECTOR), None);
    }
}
