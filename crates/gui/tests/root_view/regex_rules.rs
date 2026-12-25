//! Library › Regex rules: the rules in the order they run, turned on and off, duplicated and
//! deleted, created and edited with a preview, with the open chat showing each change at once.

use std::collections::BTreeSet;
use std::time::Duration;

use adamantine_core::config::Config;
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, FeedbackText, REGEX_RULES_SKIPPED_SELECTOR};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::editor::{EDITOR_CANCEL_SELECTOR, EDITOR_NAME_SELECTOR};
use adamantine_gui::library::regex_editor::{
    REGEX_EDITOR_ENABLED_SELECTOR, REGEX_EDITOR_PATTERN_ERROR_SELECTOR,
    REGEX_EDITOR_PATTERN_SELECTOR, REGEX_EDITOR_PREVIEW_SELECTOR,
    REGEX_EDITOR_REPLACEMENT_SELECTOR, REGEX_EDITOR_SAMPLE_SELECTOR, RegexEditor,
    regex_scope_selector, regex_target_selector,
};
use adamantine_gui::library::regex_list::{REGEX_ERROR_SELECTOR, regex_rule_switch_selector};
use adamantine_gui::library::{
    BACK_SELECTOR as LIBRARY_BACK_SELECTOR, CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR,
    DETAIL_SELECTOR as LIBRARY_DETAIL_SELECTOR, EMPTY_SELECTOR, FILTER_SELECTOR,
    FILTER_SELECTOR as LIBRARY_FILTER_SELECTOR, IMPORT_SELECTOR, Kind, LIBRARY_SELECTOR,
    NEW_SELECTOR, object_selector, rail_selector,
};
use adamantine_gui::ordered_list::{
    handle_selector as ordered_handle_selector, row_selector as ordered_row_selector,
};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Entity, FileDropEvent, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px, size,
};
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
    stored_database()
        .list_regex_rules()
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
/// Regex rules opened over it from the sidebar in a wide window. Returns the rules' ids in order.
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
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::RegexRule)));
    keys(&mut visual, filter_shortcut());
    (view, visual, stored_ids())
}

fn rule_row(id: Uuid) -> &'static str {
    leak(object_selector(Kind::RegexRule, id))
}

#[gpui::test]
async fn the_regex_rules_open_in_the_order_they_run_with_a_filter_and_cursor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());

    assert_eq!(chat_note(&view, &visual), None);
    assert_eq!(
        row_labels(&view, &visual),
        [
            "american-spelling, on, Display for Assistant",
            "broken, on, Display for User, invalid pattern",
            "shout, off, Display, Replies before saving for Assistant",
        ]
    );
    // The ordered list's row, which takes the focus, carries the label and wraps the rule's row.
    for (id, label) in ids.iter().zip(row_labels(&view, &visual)) {
        let labelled = rendered(&mut visual, leak(ordered_row_selector(&label)))
            .unwrap_or_else(|| panic!("no row is announced as {label:?}"));
        let content = rendered(&mut visual, rule_row(*id)).expect("the rule's row is drawn");
        assert!(
            labelled.contains(&content.center()),
            "{label:?} names its rule"
        );
    }
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.rail_labels())[8],
        "Regex rules, 3"
    );
    assert!(rendered(&mut visual, NEW_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, IMPORT_SELECTOR), None);

    type_into_focus(&mut visual, "SHO");
    assert_eq!(
        row_labels(&view, &visual),
        ["shout, off, Display, Replies before saving for Assistant"]
    );
    press(&mut visual, "ctrl-a backspace");

    click(&mut visual, rule_row(ids[0]));
    assert_eq!(selected_row(&view, &visual), Some(ids[0]));
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    press(&mut visual, "down down");
    assert_eq!(selected_row(&view, &visual), Some(ids[2]));
    press(&mut visual, "up");
    assert_eq!(selected_row(&view, &visual), Some(ids[1]));
}

#[gpui::test]
async fn a_kind_with_no_rules_says_so_and_offers_new_but_no_import(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_regex_rules(cx, &[]);

    assert!(rendered(&mut visual, EMPTY_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, IMPORT_SELECTOR), None);
}

#[gpui::test]
async fn a_double_click_opens_a_rules_editor_but_not_on_its_switch_or_drag_handle(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());

    double_click(&mut visual, leak(regex_rule_switch_selector(ids[0])));
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    double_click(&mut visual, leak(ordered_handle_selector(0)));
    assert_eq!(editor_breadcrumb(&view, &visual), None);

    double_click(&mut visual, rule_row(ids[0]));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Regex rules / american-spelling")
    );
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
        row_labels(&view, &visual)[0],
        "american-spelling, off, Display for Assistant"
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
            "american-spelling (copy)",
            "broken",
            "shout"
        ]
    );
    assert_eq!(
        row_labels(&view, &visual)[1],
        "american-spelling (copy), off, Display for Assistant"
    );
    assert_eq!(selected_row(&view, &visual), Some(stored_ids()[1]));
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);

    click(&mut visual, rule_row(ids[2]));
    click(&mut visual, action(Kind::RegexRule, Act::Duplicate));
    right_click(&mut visual, rule_row(ids[1]));
    choose_from_menu(&mut visual, 2);

    assert_eq!(
        stored_names(),
        [
            "american-spelling",
            "american-spelling (copy)",
            "broken",
            "broken (copy)",
            "shout",
            "shout (copy)"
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
            body: "Delete rule 2, \"broken\"? This cannot be undone.".into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);

    click(&mut visual, action(Kind::RegexRule, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(stored_names(), ["american-spelling", "shout"]);
    assert_eq!(row_labels(&view, &visual).len(), 2);

    right_click(&mut visual, rule_row(ids[0]));
    choose_from_menu(&mut visual, 3);
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete rule",
            body: "Delete rule 1, \"american-spelling\"? This cannot be undone.".into(),
        })
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_names(), ["shout"]);
    assert_eq!(shown_texts(&view, &visual), SHOWN_AS_STORED);
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn after_deleting_the_focused_rule_the_keys_act_on_the_rule_that_took_its_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[1]));
    press(&mut visual, "delete");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(stored_names(), ["american-spelling", "shout"]);

    press(&mut visual, "space");

    assert!(stored_rules()[1].2);
}

#[gpui::test]
async fn a_failed_write_reverts_the_row_and_says_why_below_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    stored_database()
        .execute_batch(&format!(
            "CREATE TRIGGER refuse_the_switch BEFORE UPDATE OF enabled ON regex_rules
             WHEN OLD.id = '{}'
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
            ids[0]
        ))
        .expect("the trigger is created");
    let before = bounds_of(&mut visual, rule_row(ids[0]));

    press(&mut visual, "space");

    assert_eq!(bounds_of(&mut visual, rule_row(ids[0])), before);

    assert_eq!(
        row_labels(&view, &visual)[0],
        "american-spelling, on, Display for Assistant"
    );
    let error = list_note(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("Could not turn the rule off: "),
        "{error}"
    );
    let shown = rendered(&mut visual, REGEX_ERROR_SELECTOR).expect("the error is drawn");
    let first_row = rendered(&mut visual, rule_row(ids[0])).expect("the row is drawn");
    let filter = bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR);
    assert!(
        first_row.top() - filter.bottom() < px(16.),
        "no room is kept above the rules: {filter:?} {first_row:?}"
    );
    assert!(shown.top() >= first_row.bottom(), "{shown:?} {first_row:?}");
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);

    click(&mut visual, rule_row(ids[1]));
    press(&mut visual, "space");
    assert_eq!(list_note(&view, &visual), None);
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
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");
    press(&mut visual, "space");
    assert!(list_note(&view, &visual).is_some());

    click(&mut visual, leak(rail_selector(Kind::SamplingPreset)));
    click(&mut visual, leak(rail_selector(Kind::RegexRule)));

    assert_eq!(list_note(&view, &visual), None);
    assert_eq!(rendered(&mut visual, REGEX_ERROR_SELECTOR), None);
}

/// A display rule that changes the assistant's spelling, one that then turns "color" into "hue",
/// so that the chat shows "The hue is red" only while the spelling rule runs first, and a
/// disabled rule.
fn chained_rules() -> [RegexRule; 3] {
    let [spelling, _, shout] = three_rules();
    [
        spelling,
        rule("hue", "color", "hue", &[Scope::Display], true),
        shout,
    ]
}

const SHOWN_WITH_THE_CHAIN: [&str; 2] = ["Hi", "The hue is red"];

#[gpui::test]
async fn alt_up_moves_the_focused_rule_says_where_it_landed_and_the_chat_applies_the_new_order(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_CHAIN);
    click(&mut visual, rule_row(ids[1]));

    press(&mut visual, "alt-up");

    assert_eq!(stored_ids(), [ids[1], ids[0], ids[2]]);
    assert!(rendered(&mut visual, "Moved to position 1 of 3").is_some());
    assert_eq!(
        row_labels(&view, &visual)[0],
        "hue, on, Display for Assistant"
    );
    assert_eq!(selected_row(&view, &visual), Some(ids[1]));
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);

    press(&mut visual, "alt-down");
    press(&mut visual, "alt-down");

    assert_eq!(stored_ids(), [ids[0], ids[2], ids[1]]);
    assert!(rendered(&mut visual, "Moved to position 3 of 3").is_some());
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_CHAIN);
}

#[gpui::test]
async fn the_cursor_scrolls_into_view_in_a_list_longer_than_the_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let rules: Vec<_> = (0..30)
        .map(|index| rule(&format!("rule-{index}"), "a", "b", &[Scope::Display], true))
        .collect();
    let (_view, mut visual, ids) = open_regex_rules(cx, &rules);
    click(&mut visual, rule_row(ids[0]));

    press(&mut visual, &["down"; 29].join(" "));

    let last = rendered(&mut visual, rule_row(ids[29])).expect("the row is drawn");
    assert!(last.bottom() <= px(720.), "{last:?}");
}

#[gpui::test]
async fn the_rule_that_takes_a_deleted_ones_place_is_scrolled_into_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let rules: Vec<_> = (0..30)
        .map(|index| rule(&format!("rule-{index}"), "a", "b", &[Scope::Display], true))
        .collect();
    let (_view, mut visual, ids) = open_regex_rules(cx, &rules);
    click(&mut visual, rule_row(ids[0]));
    press(&mut visual, "delete");
    let list = rendered(&mut visual, rule_row(ids[5])).expect("the row is drawn");
    visual.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-4000.))),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
    let first = rendered(&mut visual, rule_row(ids[1])).expect("the row is drawn");
    assert!(first.bottom() < px(0.), "the list scrolled away: {first:?}");

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let first = rendered(&mut visual, rule_row(ids[1])).expect("the row is drawn");
    assert!(first.top() >= px(0.), "{first:?}");
}

#[gpui::test]
async fn moves_made_while_one_is_stored_wait_their_turn(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    click(&mut visual, rule_row(ids[0]));
    let (release, holder) = hold_write_lock();

    visual.simulate_keystrokes("alt-down alt-down");
    visual.run_until_parked();
    assert!(view.read_with(&visual, |view, _| view.work_busy()));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_eq!(stored_ids(), [ids[1], ids[2], ids[0]]);
    assert!(rendered(&mut visual, "Moved to position 3 of 3").is_some());
    assert_eq!(list_note(&view, &visual), None);
    assert_eq!(selected_row(&view, &visual), Some(ids[0]));
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);
}

#[gpui::test]
async fn a_move_made_before_a_delete_is_stored_lands_where_the_list_showed_it(
    cx: &mut TestAppContext,
) {
    let rules = ["a", "b", "c", "d"].map(|name| rule(name, name, "x", &[Scope::Display], true));
    for (from, keys, expected) in [
        (3, "alt-up", ["b", "d", "c"]),
        (2, "alt-up alt-up", ["c", "b", "d"]),
        (1, "alt-down alt-down", ["c", "d", "b"]),
    ] {
        let _data_dir = isolated_data_dir();
        let (_view, mut visual, ids) = open_regex_rules(cx, &rules);
        click(&mut visual, rule_row(ids[0]));
        press(&mut visual, "delete");
        let (release, holder) = hold_write_lock();
        click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

        click_unsettled(&mut visual, rule_row(ids[from]));
        press_unsettled(&mut visual, keys);
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
        settle_stored_work(&mut visual);

        assert_eq!(stored_names(), expected, "{keys}");
    }
}

#[gpui::test]
async fn a_repeated_duplicate_key_stores_one_copy(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    click(&mut visual, rule_row(ids[0]));
    let (release, holder) = hold_write_lock();

    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_eq!(stored_ids().len(), ids.len() + 1);
}

#[gpui::test]
async fn a_failed_change_says_why_and_the_one_asked_for_after_it_is_still_stored(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    click(&mut visual, rule_row(ids[0]));
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");
    let (release, holder) = hold_write_lock();
    visual.simulate_keystrokes("space down space");
    visual.run_until_parked();
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_eq!(stored_ids(), [ids[1], ids[2]]);
    assert_eq!(
        row_labels(&view, &visual),
        [
            "hue, off, Display for Assistant",
            "shout, off, Display, Replies before saving for Assistant",
        ]
    );
    let error = list_note(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("Could not turn the rule off: "),
        "{error}"
    );
}

#[gpui::test]
async fn a_failed_move_shows_the_rules_as_they_are_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    click(&mut visual, rule_row(ids[1]));
    stored_database()
        .delete_regex_rule(ids[1])
        .expect("the rule is deleted behind the app");

    press(&mut visual, "alt-up");

    assert_eq!(
        row_labels(&view, &visual),
        [
            "american-spelling, on, Display for Assistant",
            "shout, off, Display, Replies before saving for Assistant",
        ]
    );
    let error = list_note(&view, &visual).expect("the failure is shown");
    assert!(error.starts_with("Could not move the rule: "), "{error}");
    assert_eq!(rendered(&mut visual, "Moved to position 1 of 3"), None);
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);
}

#[gpui::test]
async fn after_a_press_between_the_rows_the_keys_move_the_rule_at_the_cursor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    let last = rendered(&mut visual, rule_row(ids[2])).expect("the row is drawn");
    visual.simulate_click(
        point(last.center().x, last.bottom() + px(40.)),
        Modifiers::none(),
    );

    press(&mut visual, "alt-down");

    assert_eq!(stored_ids(), [ids[1], ids[0], ids[2]]);
}

#[gpui::test]
async fn rules_cannot_be_moved_while_the_filter_hides_some(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    type_into_focus(&mut visual, "s");
    assert_eq!(row_labels(&view, &visual).len(), 2);
    click(&mut visual, rule_row(ids[0]));

    press(&mut visual, "alt-down");

    assert_eq!(stored_ids(), ids);
    assert_eq!(selected_row(&view, &visual), Some(ids[0]));
}

#[gpui::test]
async fn a_move_is_not_announced_again_after_a_filter_that_nothing_matches(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    click(&mut visual, rule_row(ids[0]));
    press(&mut visual, "alt-down");
    let announcement = "Moved to position 2 of 3";
    assert!(rendered(&mut visual, announcement).is_some());

    click(&mut visual, FILTER_SELECTOR);
    type_into_focus(&mut visual, "z");
    assert!(row_labels(&view, &visual).is_empty());
    press(&mut visual, "backspace");

    assert_eq!(rendered(&mut visual, announcement), None);
    assert_eq!(row_labels(&view, &visual).len(), 3);
}

#[gpui::test]
async fn the_drag_handles_are_hidden_while_the_filter_hides_rules(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_regex_rules(cx, &chained_rules());
    let handle = leak(ordered_handle_selector(0));
    assert!(rendered(&mut visual, handle).is_some());

    type_into_focus(&mut visual, "s");

    assert_eq!(rendered(&mut visual, handle), None);
}

#[gpui::test]
async fn a_click_on_a_grip_puts_the_cursor_on_its_rule_and_moves_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &chained_rules());
    click(&mut visual, rule_row(ids[0]));

    click(&mut visual, leak(ordered_handle_selector(2)));

    assert_eq!(selected_row(&view, &visual), Some(ids[2]));
    assert_eq!(stored_ids(), ids);
    press(&mut visual, "space");
    assert!(
        stored_rules()[2].2,
        "the keys act on the rule whose grip was pressed"
    );
}

#[gpui::test]
async fn enter_on_a_rule_in_a_narrow_window_shows_its_details(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules_in(cx, &three_rules(), NARROW_WINDOW);
    click(&mut visual, rule_row(ids[1]));
    click(&mut visual, LIBRARY_BACK_SELECTOR);
    assert_eq!(rendered(&mut visual, LIBRARY_BACK_SELECTOR), None);
    assert_eq!(selected_row(&view, &visual), Some(ids[1]));

    press(&mut visual, "enter");

    assert!(rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_some());
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
}

#[gpui::test]
async fn a_failed_duplicate_or_delete_says_why_above_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");

    press(&mut visual, DUPLICATE_ITEM_KEYS);

    let error = list_note(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("Could not duplicate the rule: "),
        "{error}"
    );
    assert_eq!(stored_names(), ["broken", "shout"]);

    click(&mut visual, rule_row(ids[1]));
    press(&mut visual, "delete");
    stored_database()
        .delete_regex_rule(ids[1])
        .expect("the rule is deleted behind the app");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let error = list_note(&view, &visual).expect("the failure is shown");
    assert!(error.starts_with("Could not delete the rule: "), "{error}");
    assert_eq!(stored_names(), ["shout"]);
}

#[gpui::test]
async fn a_refused_delete_that_finds_no_rule_left_leaves_the_narrow_details(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let [only, ..] = three_rules();
    let (_view, mut visual, ids) = open_regex_rules_in(cx, &[only], NARROW_WINDOW);
    click(&mut visual, rule_row(ids[0]));
    click(&mut visual, action(Kind::RegexRule, Act::Delete));
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(rendered(&mut visual, EMPTY_SELECTOR).is_some());
    assert_toast_text(&feedback, "Could not change the regex rules");
}

/// Asks to delete `rule`, does `leave` before that is stored, and checks that the focus then stays
/// where it is.
fn assert_late_delete_leaves_the_focus(
    visual: &mut VisualTestContext,
    rule: Uuid,
    leave: impl FnOnce(&mut VisualTestContext),
) {
    click(visual, rule_row(rule));
    click(visual, action(Kind::RegexRule, Act::Delete));
    let held = hold_write_lock();
    click_unsettled(visual, CONFIRM_ACCEPT_SELECTOR);
    leave(visual);
    let before = visual.update(|window, cx| window.focused(cx));

    store_what_waits(held, visual);

    assert!(!stored_ids().contains(&rule));
    assert!(visual.update(|window, cx| window.focused(cx)) == before);
}

#[gpui::test]
async fn a_delete_stored_once_another_section_shows_leaves_the_focus(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, ids) = open_regex_rules(cx, &three_rules());

    assert_late_delete_leaves_the_focus(&mut visual, ids[0], |visual| {
        click_unsettled(visual, leak(rail_selector(Kind::Macro)));
    });
}

#[gpui::test]
async fn a_delete_stored_once_an_import_is_open_leaves_the_focus(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let [only, ..] = three_rules();
    let (view, mut visual, ids) = open_regex_rules(cx, &[only]);
    let (_files, paths) = files_to_import(&[("notes.txt", "A prompt")]);

    assert_late_delete_leaves_the_focus(&mut visual, ids[0], |visual| {
        let position = bounds_of(visual, LIBRARY_SELECTOR).center();
        drag_files_over(visual, position, &paths);
        visual.simulate_event(FileDropEvent::Submit { position });
        visual.run_until_parked();
        assert!(import_view(&view, visual).is_some());
    });
}

#[gpui::test]
async fn a_refused_delete_in_the_narrow_details_is_raised_as_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (_view, mut visual, ids) = open_regex_rules_in(cx, &three_rules(), NARROW_WINDOW);
    click(&mut visual, rule_row(ids[0]));
    click(&mut visual, action(Kind::RegexRule, Act::Delete));
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_some());
    assert_toast_text(&feedback, "Could not change the regex rules");
}

#[gpui::test]
async fn a_change_that_fails_after_the_library_closed_is_raised_as_a_toast(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");
    let (release, holder) = hold_write_lock();
    visual.simulate_keystrokes("space");
    visual.run_until_parked();

    let close = rendered(&mut visual, LIBRARY_CLOSE_SELECTOR).expect("Close is drawn");
    visual.simulate_click(close.center(), Modifiers::none());
    visual.run_until_parked();
    assert!(library_closed(&view, &visual));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_toast_text(&feedback, "Could not change the regex rules");
}

#[gpui::test]
async fn a_change_that_fails_and_finds_no_rule_left_is_raised_as_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let [only, ..] = three_rules();
    let (_view, mut visual, ids) = open_regex_rules(cx, &[only]);
    click(&mut visual, rule_row(ids[0]));
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");

    visual.simulate_keystrokes("space");
    settle_stored_work(&mut visual);

    assert!(rendered(&mut visual, EMPTY_SELECTOR).is_some());
    assert_toast_text(&feedback, "Could not change the regex rules");
}

#[gpui::test]
async fn a_change_that_fails_once_another_section_shows_is_raised_as_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    let held = hold_write_lock_then(format!("DELETE FROM regex_rules WHERE id = '{}'", ids[0]));
    press_unsettled(&mut visual, "space");

    click_unsettled(&mut visual, leak(rail_selector(Kind::SamplingPreset)));
    store_what_waits(held, &mut visual);

    assert_toast_text(&feedback, "Could not change the regex rules");
    assert_eq!(list_note(&view, &visual), None);
}

#[gpui::test]
async fn rules_that_cannot_be_read_after_the_library_closed_are_raised_as_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    let held = hold_write_lock_then(format!(
        "UPDATE regex_rules SET name = x'ff' WHERE id = '{}'",
        ids[1]
    ));
    press_unsettled(&mut visual, "space");

    click_unsettled(&mut visual, LIBRARY_CLOSE_SELECTOR);
    assert!(library_closed(&view, &visual));
    store_what_waits(held, &mut visual);

    assert_toast_text(&feedback, "Could not read the regex rules");
}

/// Makes every later opening of the database for writing fail, and leaves it readable: a writer
/// restricts the permissions of the write-ahead log beside the path it opened, which is no file of
/// SQLite's here but one whose permissions nobody can change.
#[cfg(target_os = "linux")]
fn refuse_writers() -> std::io::Result<()> {
    let path = |suffix: &str| adamantine_config::data_dir().join(suffix);
    for suffix in ["", "-wal", "-shm"] {
        std::fs::rename(
            path(&format!("data.db{suffix}")),
            path(&format!("moved.db{suffix}")),
        )?;
    }
    std::os::unix::fs::symlink(path("moved.db"), path("data.db"))?;
    std::os::unix::fs::symlink("/proc/self/status", path("data.db-wal"))
}

#[cfg(target_os = "linux")]
#[gpui::test]
async fn after_a_switch_that_could_not_open_the_database_the_chat_applies_the_stored_rules(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    stored_database()
        .set_regex_rule_enabled(ids[2], true)
        .expect("the rule is turned on behind the app");
    refuse_writers().expect("the database is moved");

    press(&mut visual, "space");

    let error = list_note(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("Could not turn the rule off: failed to restrict permissions"),
        "{error}"
    );
    assert_eq!(shown_texts(&view, &visual), ["Hi", "The color is RED"]);
}

/// Selects the field's text, which is then replaced by what is typed. Unlike `type_into`, ends
/// without Enter, which a multi-line field takes as a new line.
fn type_in_field(visual: &mut VisualTestContext, selector: &'static str, text: &str) {
    click(visual, selector);
    visual.simulate_keystrokes("ctrl-a");
    if text.is_empty() {
        visual.simulate_keystrokes("backspace");
    } else {
        visual.simulate_input(text);
    }
    visual.run_until_parked();
}

fn editor_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&RegexEditor, &gpui::App) -> T,
) -> T {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<RegexEditor>()
            .expect("the rule editor is open");
        read(editor.read(cx), cx)
    })
}

fn editor_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    library(view, visual).read_with(visual, |library, _| {
        library.editor::<RegexEditor>().is_some()
    })
}

fn pattern_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    editor_value(view, visual, |editor, _| {
        editor.pattern_error().map(str::to_owned)
    })
}

fn preview(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    editor_value(view, visual, |editor, _| {
        editor.preview().map(str::to_owned)
    })
}

fn stored_rule(id: Uuid) -> RegexRule {
    stored_database()
        .list_regex_rules()
        .expect("the rules are listed")
        .into_iter()
        .find(|stored| stored.id == id)
        .expect("the rule is stored")
        .rule
}

#[gpui::test]
async fn new_opens_an_editor_whose_save_appends_the_rule_and_the_chat_shows_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &three_rules());

    click(&mut visual, NEW_SELECTOR);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Regex rules / New rule")
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, _| (
            editor.scopes().iter().copied().collect::<Vec<_>>(),
            editor.targets().iter().copied().collect::<Vec<_>>(),
            editor.is_enabled(),
        )),
        (vec![Scope::Display], vec![RuleTarget::Assistant], true)
    );
    type_in_field(&mut visual, EDITOR_NAME_SELECTOR, "  blue  ");
    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "red");
    type_in_field(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR, "blue");
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert_eq!(
        stored_names(),
        ["american-spelling", "broken", "shout", "blue"]
    );
    let stored = stored_ids();
    assert_eq!(
        stored_rule(stored[3]),
        RegexRule {
            targets: BTreeSet::from([RuleTarget::Assistant]),
            ..rule("blue", "red", "blue", &[Scope::Display], true)
        }
    );
    assert!(!editor_open(&view, &visual));
    assert_eq!(selected_row(&view, &visual), Some(stored[3]));
    assert_eq!(row_labels(&view, &visual).len(), 4);
    assert_eq!(shown_texts(&view, &visual), ["Hi", "The color is blue"]);
}

#[gpui::test]
async fn ctrl_n_and_toolbar_new_open_the_editor_and_cancel_leaves_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &[]);

    click(&mut visual, NEW_SELECTOR);
    assert!(editor_open(&view, &visual));
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_names(), Vec::<String>::new());

    press(&mut visual, NEW_ITEM_KEYS);
    assert!(editor_open(&view, &visual));
    press(&mut visual, "escape");
    assert!(!editor_open(&view, &visual));
}

#[gpui::test]
async fn edit_opens_the_rule_from_f2_the_detail_panel_and_the_context_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));

    press(&mut visual, "f2");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Regex rules / american-spelling")
    );
    assert_eq!(editor_name(&view, &visual), "american-spelling");
    assert_eq!(
        editor_value(&view, &visual, |editor, cx| (
            editor.pattern(cx),
            editor.replacement(cx)
        )),
        ("colour".to_owned(), "color".to_owned())
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(!editor_open(&view, &visual));

    click(&mut visual, action(Kind::RegexRule, Act::Edit));
    assert!(editor_open(&view, &visual));
    click(&mut visual, EDITOR_CANCEL_SELECTOR);

    right_click(&mut visual, rule_row(ids[2]));
    choose_from_menu(&mut visual, 1);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Regex rules / shout")
    );
    assert!(!editor_value(&view, &visual, |editor, _| editor.is_enabled()));
}

#[gpui::test]
async fn the_compile_error_shows_while_typing_and_a_save_that_cannot_be_stored_is_refused(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &three_rules());
    click(&mut visual, NEW_SELECTOR);
    assert_eq!(pattern_error(&view, &visual), None);
    assert_eq!(
        rendered(&mut visual, REGEX_EDITOR_PATTERN_ERROR_SELECTOR),
        None
    );

    let below = bounds_of(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR);
    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "(unclosed");
    assert_eq!(
        bounds_of(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR),
        below
    );
    assert!(
        pattern_error(&view, &visual).is_some_and(|error| error.contains("unclosed group")),
        "{:?}",
        pattern_error(&view, &visual)
    );
    assert!(rendered(&mut visual, REGEX_EDITOR_PATTERN_ERROR_SELECTOR).is_some());

    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(name_error(&view, &visual).as_deref(), Some("Name the rule"));
    type_in_field(&mut visual, EDITOR_NAME_SELECTOR, "fresh");
    assert_eq!(name_error(&view, &visual), None);
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Fix the pattern to save")
    );

    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "red");
    assert_eq!(pattern_error(&view, &visual), None);
    assert_eq!(
        rendered(&mut visual, REGEX_EDITOR_PATTERN_ERROR_SELECTOR),
        None
    );
    click(&mut visual, regex_scope_selector(Scope::Display));
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Choose at least one scope")
    );
    click(&mut visual, regex_scope_selector(Scope::Display));
    click(&mut visual, regex_target_selector(RuleTarget::Assistant));
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Choose at least one target")
    );

    assert!(editor_open(&view, &visual));
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);
}

#[gpui::test]
async fn a_bad_pattern_and_any_result_leave_the_form_and_the_result_box_where_they_were(
    cx: &mut TestAppContext,
) {
    const FIELDS: [&str; 4] = [
        REGEX_EDITOR_PATTERN_SELECTOR,
        REGEX_EDITOR_REPLACEMENT_SELECTOR,
        REGEX_EDITOR_SAMPLE_SELECTOR,
        REGEX_EDITOR_PREVIEW_SELECTOR,
    ];
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &three_rules());
    click(&mut visual, NEW_SELECTOR);
    type_in_field(&mut visual, EDITOR_NAME_SELECTOR, "fresh");
    type_in_field(
        &mut visual,
        REGEX_EDITOR_SAMPLE_SELECTOR,
        "o o o o o o o o o o o o",
    );
    let places = |visual: &mut VisualTestContext| FIELDS.map(|field| bounds_of(visual, field));

    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "");
        type_in_field(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR, "");
        let before = places(&mut visual);
        assert!(rendered(&mut visual, "regex-editor-pattern-help").is_some());

        type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "(unclosed");
        press(&mut visual, SAVE_DRAFT_KEYS);
        assert_eq!(
            editor_error(&view, &visual).as_deref(),
            Some("Fix the pattern to save")
        );
        assert!(rendered(&mut visual, REGEX_EDITOR_PATTERN_ERROR_SELECTOR).is_some());
        assert_eq!(places(&mut visual), before, "{window:?}: two messages");

        type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "o");
        type_in_field(
            &mut visual,
            REGEX_EDITOR_REPLACEMENT_SELECTOR,
            "replaced by many words ",
        );
        assert!(preview(&view, &visual).is_some_and(|result| result.len() > 200));
        assert_eq!(places(&mut visual), before, "{window:?}: a long result");
    }
}

#[gpui::test]
async fn the_preview_applies_only_the_draft_even_when_it_is_disabled_and_applies_to_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &three_rules());
    click(&mut visual, NEW_SELECTOR);
    click(&mut visual, REGEX_EDITOR_ENABLED_SELECTOR);
    click(&mut visual, regex_scope_selector(Scope::Display));
    click(&mut visual, regex_target_selector(RuleTarget::Assistant));
    type_in_field(
        &mut visual,
        REGEX_EDITOR_PATTERN_SELECTOR,
        r"(?i)(\w+) (\w+)",
    );
    type_in_field(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR, "$2 $1");
    assert!(!editor_value(&view, &visual, |editor, _| editor.is_enabled()));

    type_in_field(&mut visual, REGEX_EDITOR_SAMPLE_SELECTOR, "Colour red");

    assert_eq!(preview(&view, &visual).as_deref(), Some("red Colour"));
    assert!(!outlined(&mut visual, REGEX_EDITOR_PREVIEW_SELECTOR));
    // The footer covers the box until the form is scrolled to its end.
    let position = bounds_of(&mut visual, REGEX_EDITOR_SAMPLE_SELECTOR).center();
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
        ..ScrollEvent::default()
    });
    click(&mut visual, REGEX_EDITOR_PREVIEW_SELECTOR);
    assert!(outlined(&mut visual, REGEX_EDITOR_PREVIEW_SELECTOR));
    visual.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("red Colour"),
        "the result is selectable"
    );

    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "(unclosed");
    assert_eq!(preview(&view, &visual), None);
    assert!(pattern_error(&view, &visual).is_some());
    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "colour");
    type_in_field(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR, "hue");
    assert_eq!(
        preview(&view, &visual).as_deref(),
        Some("Colour red"),
        "the match is case sensitive, and the other rules do not apply"
    );
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);
    assert_eq!(shown_texts(&view, &visual), SHOWN_WITH_THE_SPELLING_RULE);
}

#[gpui::test]
async fn the_sample_is_never_saved_and_does_not_make_the_draft_changed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    press(&mut visual, "f2");

    type_in_field(&mut visual, REGEX_EDITOR_SAMPLE_SELECTOR, "A colour");
    assert_eq!(preview(&view, &visual).as_deref(), Some("A color"));
    click(&mut visual, EDITOR_CANCEL_SELECTOR);

    assert!(!editor_open(&view, &visual));
    assert!(!guard_open(&mut visual));
    press(&mut visual, "f2");
    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.sample(cx)),
        ""
    );
}

#[gpui::test]
async fn saving_an_edit_rebuilds_the_chat_and_a_failed_write_keeps_the_editor_and_the_rules(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_regex_rules(cx, &three_rules());
    click(&mut visual, rule_row(ids[0]));
    press(&mut visual, "f2");
    type_in_field(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR, "COLOR");

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_rule(ids[0]).replacement, "COLOR");
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);
    assert_eq!(shown_texts(&view, &visual), ["Hi", "The COLOR is red"]);
    assert_eq!(selected_row(&view, &visual), Some(ids[0]));

    press(&mut visual, "f2");
    type_in_field(&mut visual, REGEX_EDITOR_REPLACEMENT_SELECTOR, "hue");
    stored_database()
        .delete_regex_rule(ids[0])
        .expect("the rule is deleted behind the app");

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(editor_open(&view, &visual));
    assert_eq!(
        editor_error(&view, &visual),
        Some(format!("regex rule not found: {}", ids[0]))
    );
    assert_eq!(list_note(&view, &visual), None);
    assert_eq!(shown_texts(&view, &visual), ["Hi", "The COLOR is red"]);
    assert_eq!(stored_names(), ["broken", "shout"]);
}

#[gpui::test]
async fn typing_a_sample_keeps_why_the_save_was_refused(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &three_rules());
    click(&mut visual, NEW_SELECTOR);
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(name_error(&view, &visual).as_deref(), Some("Name the rule"));

    type_in_field(&mut visual, REGEX_EDITOR_SAMPLE_SELECTOR, "A colour");
    assert_eq!(name_error(&view, &visual).as_deref(), Some("Name the rule"));

    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "colour");
    assert_eq!(name_error(&view, &visual), None);
}

#[gpui::test]
async fn leaving_a_changed_draft_asks_first_and_an_unchanged_one_does_not(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_regex_rules(cx, &three_rules());
    click(&mut visual, NEW_SELECTOR);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(!guard_open(&mut visual));
    assert!(!editor_open(&view, &visual));

    click(&mut visual, NEW_SELECTOR);
    type_in_field(&mut visual, EDITOR_NAME_SELECTOR, "kept");
    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "red");
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(guard_open(&mut visual));
    assert!(editor_open(&view, &visual));

    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_names(), ["american-spelling", "broken", "shout"]);

    click(&mut visual, NEW_SELECTOR);
    type_in_field(&mut visual, EDITOR_NAME_SELECTOR, "kept");
    type_in_field(&mut visual, REGEX_EDITOR_PATTERN_SELECTOR, "red");
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);
    assert!(!editor_open(&view, &visual));
    assert_eq!(
        stored_names(),
        ["american-spelling", "broken", "shout", "kept"]
    );
}

fn open_chat_with_rules(
    cx: &mut TestAppContext,
    rules: &[RegexRule],
) -> (Entity<AppView>, VisualTestContext) {
    let (view, visual, _) = open_chat_configured_with_rules(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Hi")],
        rules,
    );
    (view, visual)
}

#[gpui::test]
async fn startup_skips_enabled_invalid_rules_with_a_toast_that_opens_the_rules(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let rules = [
        rule("broken", "(unclosed", "", &[Scope::Display], true),
        rule("also-broken", "[a-", "", &[Scope::Display], true),
        rule("disabled-broken", "(x", "", &[Scope::Display], false),
        rule("fine", "colour", "color", &[Scope::Display], true),
    ];
    let (view, mut visual) = open_chat_with_rules(cx, &rules);
    allow_library_reads(&visual);

    assert_toast_text(&feedback, "2 regex rules skipped");
    assert_eq!(
        feedback.borrow().len(),
        1,
        "the toast is raised once: {:?}",
        feedback.borrow()
    );
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));

    advance_feedback_clock(&visual, Duration::from_secs(6));
    click(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.library().is_some())
    });

    assert_eq!(
        row_labels(&view, &visual),
        [
            "broken, on, Display for Assistant, invalid pattern",
            "also-broken, on, Display for Assistant, invalid pattern",
            "disabled-broken, off, Display for Assistant, invalid pattern",
            "fine, on, Display for Assistant",
        ]
    );
}

#[gpui::test]
async fn startup_says_nothing_when_every_enabled_rule_compiles(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let rules = [
        rule("disabled-broken", "(x", "", &[Scope::Display], false),
        rule("fine", "colour", "color", &[Scope::Display], true),
    ];
    let (_view, _visual) = open_chat_with_rules(cx, &rules);

    assert!(
        feedback.borrow().is_empty(),
        "nothing is reported: {:?}",
        feedback.borrow()
    );
}
