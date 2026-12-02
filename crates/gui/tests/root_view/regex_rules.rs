//! Library › Regex rules: the rules in the order they run, turned on and off, duplicated and
//! deleted, with the open chat showing each change at once.

use std::collections::BTreeSet;

use adamantine_app::regex_rules;
use adamantine_core::config::Config;
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, FeedbackText};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::keyboard::DUPLICATE_ITEM_KEYS;
use adamantine_gui::library::{
    BACK_SELECTOR as LIBRARY_BACK_SELECTOR, DETAIL_SELECTOR as LIBRARY_DETAIL_SELECTOR,
    EMPTY_NEW_SELECTOR, EMPTY_SELECTOR, IMPORT_SELECTOR, Kind, NEW_SELECTOR, REGEX_DELETE_SELECTOR,
    REGEX_DUPLICATE_SELECTOR, REGEX_ERROR_SELECTOR, rail_selector, regex_rule_row_selector,
    regex_rule_switch_selector,
};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use uuid::Uuid;

use crate::support::*;

const SHOWN_WITH_THE_SPELLING_RULE: [&str; 2] = ["Hi", "The color is red"];
const SHOWN_AS_STORED: [&str; 2] = ["Hi", "The colour is red"];

fn rule(
    name: &str,
    pattern: &str,
    replacement: &str,
    scopes: &[Scope],
    enabled: bool,
) -> RegexRule {
    RegexRule {
        name: name.to_owned(),
        pattern: pattern.to_owned(),
        replacement: replacement.to_owned(),
        scopes: BTreeSet::from_iter(scopes.iter().copied()),
        targets: BTreeSet::from([RuleTarget::Assistant]),
        enabled,
    }
}

/// A display rule that changes the assistant's spelling, one whose pattern does not compile, and
/// a disabled one that shouts "red".
fn three_rules() -> [RegexRule; 3] {
    [
        rule(
            "american-spelling",
            "colour",
            "color",
            &[Scope::Display],
            true,
        ),
        RegexRule {
            targets: BTreeSet::from([RuleTarget::User]),
            ..rule("broken", "(unclosed", "", &[Scope::Display], true)
        },
        rule(
            "shout",
            "red",
            "RED",
            &[Scope::Display, Scope::PromptRecv],
            false,
        ),
    ]
}

fn stored_rules() -> Vec<(Uuid, String, bool)> {
    regex_rules::list(&stored_database())
        .expect("the rules are listed")
        .into_iter()
        .map(|stored| (stored.id, stored.rule.name, stored.rule.enabled))
        .collect()
}

fn stored_ids() -> Vec<Uuid> {
    stored_rules().into_iter().map(|(id, _, _)| id).collect()
}

fn stored_names() -> Vec<String> {
    stored_rules()
        .into_iter()
        .map(|(_, name, _)| name)
        .collect()
}

/// A chat showing "The colour is red" from the assistant, with `rules` stored, and Library ›
/// Regex rules opened over it by `/regex` in a wide window. Returns the rules' ids in order.
fn open_regex_rules(
    cx: &mut TestAppContext,
    rules: &[RegexRule],
) -> (Entity<AppView>, VisualTestContext, Vec<Uuid>) {
    open_regex_rules_in(cx, rules, WIDE_WINDOW)
}

/// [`open_regex_rules`] in a window `width` wide.
fn open_regex_rules_in(
    cx: &mut TestAppContext,
    rules: &[RegexRule],
    width: f32,
) -> (Entity<AppView>, VisualTestContext, Vec<Uuid>) {
    let (view, mut visual, _) = open_chat_configured_with_rules(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Hi"), (Role::Assistant, "The colour is red")],
        rules,
    );
    visual.simulate_resize(size(px(width), px(720.)));
    allow_library_reads(&visual);
    submit(&mut visual, "/regex");
    (view, visual, stored_ids())
}

fn rule_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.regex_rule_labels())
}

fn selected_rule(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, _| library.selected_regex_rule())
}

fn list_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| {
        library.regex_rule_error().map(str::to_owned)
    })
}

fn rule_row(id: Uuid) -> &'static str {
    leak(regex_rule_row_selector(id))
}

#[gpui::test]
async fn slash_regex_opens_the_rules_in_the_order_they_run_with_a_filter_and_cursor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());

    assert_eq!(chat_note(&view, &visual), None);
    assert_eq!(
        rule_labels(&view, &visual),
        [
            "american-spelling, on, Display · Assistant",
            "broken, on, Display · User, invalid pattern",
            "shout, off, Display, Prompt receive · Assistant",
        ]
    );
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.rail_labels())[3],
        "Regex rules, 3"
    );
    assert_eq!(rendered(&mut visual, NEW_SELECTOR), None);
    assert_eq!(rendered(&mut visual, IMPORT_SELECTOR), None);

    type_into_focus(&mut visual, "SHO");
    assert_eq!(
        rule_labels(&view, &visual),
        ["shout, off, Display, Prompt receive · Assistant"]
    );
    press(&mut visual, "ctrl-a backspace");

    click(&mut visual, rule_row(ids[0]));
    assert_eq!(selected_rule(&view, &visual), Some(ids[0]));
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    press(&mut visual, "down down");
    assert_eq!(selected_rule(&view, &visual), Some(ids[2]));
    press(&mut visual, "up");
    assert_eq!(selected_rule(&view, &visual), Some(ids[1]));
}

#[gpui::test]
async fn a_kind_with_no_rules_says_so_and_offers_no_import(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_regex_rules(cx, &[]);

    assert!(rendered(&mut visual, EMPTY_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, EMPTY_NEW_SELECTOR), None);
    assert_eq!(rendered(&mut visual, IMPORT_SELECTOR), None);
}

#[gpui::test]
async fn space_turns_the_focused_rule_on_and_off_and_the_chat_shows_it_at_once(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);
    click(&mut visual, rule_row(ids[0]));

    press(&mut visual, "space");

    assert_eq!(
        rule_labels(&view, &visual)[0],
        "american-spelling, off, Display · Assistant"
    );
    assert!(!stored_rules()[0].2);
    assert_eq!(shown_texts(&view, &visual), SHOWN_AS_STORED);

    press(&mut visual, "space");
    press(&mut visual, "down down space");

    assert_eq!(
        stored_rules()
            .into_iter()
            .map(|(_, _, enabled)| enabled)
            .collect::<Vec<_>>(),
        [true, true, true]
    );
    assert_eq!(shown_texts(&view, &visual), ["Hi", "The color is RED"]);
}

#[gpui::test]
async fn a_duplicate_is_a_disabled_copy_directly_below_its_rule(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));

    press(&mut visual, DUPLICATE_ITEM_KEYS);

    assert_eq!(
        stored_names(),
        [
            "american-spelling",
            "american-spelling copy",
            "broken",
            "shout"
        ]
    );
    assert_eq!(
        rule_labels(&view, &visual)[1],
        "american-spelling copy, off, Display · Assistant"
    );
    assert_eq!(selected_rule(&view, &visual), Some(stored_ids()[1]));
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);

    click(&mut visual, rule_row(ids[2]));
    click(&mut visual, REGEX_DUPLICATE_SELECTOR);
    right_click(&mut visual, rule_row(ids[1]));
    choose_from_menu(&mut visual, 1);

    assert_eq!(
        stored_names(),
        [
            "american-spelling",
            "american-spelling copy",
            "broken",
            "broken copy",
            "shout",
            "shout copy"
        ]
    );
}

#[gpui::test]
async fn delete_asks_naming_the_rule_and_its_place_with_the_focus_on_cancel(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[1]));

    press(&mut visual, "delete");

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete rule",
            body: "Delete rule 2, broken? This cannot be undone.".into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);

    click(&mut visual, REGEX_DELETE_SELECTOR);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(stored_names(), ["american-spelling", "shout"]);
    assert_eq!(rule_labels(&view, &visual).len(), 2);

    right_click(&mut visual, rule_row(ids[0]));
    choose_from_menu(&mut visual, 2);
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete rule",
            body: "Delete rule 1, american-spelling? This cannot be undone.".into(),
        })
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_names(), ["shout"]);
    assert_eq!(shown_texts(&view, &visual), SHOWN_AS_STORED);
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn a_failed_write_reverts_the_row_and_says_why_above_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    regex_rules::delete(&stored_database(), ids[0]).expect("the rule is deleted behind the app");

    press(&mut visual, "space");

    assert_eq!(
        rule_labels(&view, &visual)[0],
        "american-spelling, on, Display · Assistant"
    );
    let error = list_error(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("Could not turn the rule off: "),
        "{error}"
    );
    let shown = rendered(&mut visual, REGEX_ERROR_SELECTOR).expect("the error is drawn");
    let first_row = rendered(&mut visual, rule_row(ids[0])).expect("the row is drawn");
    assert!(shown.bottom() <= first_row.top(), "{shown:?} {first_row:?}");
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);

    click(&mut visual, rule_row(ids[1]));
    press(&mut visual, "space");
    assert_eq!(list_error(&view, &visual), None);
}

#[gpui::test]
async fn clicking_a_rules_switch_in_a_narrow_window_turns_it_off_and_stays_on_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules_in(cx, &three_rules(), NARROW_WINDOW);

    click(&mut visual, leak(regex_rule_switch_selector(ids[0])));

    assert!(!stored_rules()[0].2);
    assert_eq!(shown_texts(&view, &visual), SHOWN_AS_STORED);
    assert!(rendered(&mut visual, rule_row(ids[0])).is_some());
    assert_eq!(rendered(&mut visual, LIBRARY_BACK_SELECTOR), None);
}

#[gpui::test]
async fn leaving_the_kind_dismisses_why_a_change_failed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    regex_rules::delete(&stored_database(), ids[0]).expect("the rule is deleted behind the app");
    press(&mut visual, "space");
    assert!(list_error(&view, &visual).is_some());

    click(&mut visual, leak(rail_selector(Kind::SamplingPreset)));
    click(&mut visual, leak(rail_selector(Kind::RegexRule)));

    assert_eq!(list_error(&view, &visual), None);
    assert_eq!(rendered(&mut visual, REGEX_ERROR_SELECTOR), None);
}
