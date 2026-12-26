//! Where the parts of every dialog are in the smallest window and in a normal one.

use std::ops::Range;

use adamantine_app::preset_store;
use adamantine_app::regex_rules;
use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::settings::{NumberSetting, PromptKind};
use adamantine_core::files::{FileSummary, build_snapshot_body, content_hash_hex};
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::preset::{ContextPreset, ReasoningPreset, builtin_instruct_presets};
use adamantine_core::regex_rules::Target as RuleTarget;
use adamantine_core::session::{Message, MessageTree, Role, Session, generate_session_id};
use adamantine_core::worldinfo::{Entry, WorldBook};
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    ATTACHMENT_VIEWER_COPY_SELECTOR, ATTACHMENT_VIEWER_NAME_SELECTOR,
    ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR, ATTACHMENT_VIEWER_TEXT_SELECTOR,
    attachment_chip_selector,
};
use adamantine_gui::group_settings::{
    SCENARIO_EXPAND_SELECTOR, speaker_mode_selector, talkativeness_slider_selector,
};
use adamantine_gui::import_view::{IMPORT_COMMIT_SELECTOR, row_selector};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::character_editor::CHARACTER_EDITOR_DEPTH_SELECTOR;
use adamantine_gui::library::context_editor::CONTEXT_EDITOR_EXPAND_SELECTOR;
use adamantine_gui::library::editor::{EDITOR_CANCEL_SELECTOR, EDITOR_SAVE_SELECTOR};
use adamantine_gui::library::importing::IMPORT_BACK_SELECTOR;
use adamantine_gui::library::instruct_editor::INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR;
use adamantine_gui::library::items::macro_row_selector;
use adamantine_gui::library::reasoning_editor::REASONING_EDITOR_SUFFIX_SELECTOR;
use adamantine_gui::library::regex_editor::REGEX_EDITOR_PREVIEW_SELECTOR;
use adamantine_gui::library::sampling_editor::parameter_selector;
use adamantine_gui::library::theme_colours::colour_group_selector;
use adamantine_gui::library::theme_list::theme_selector;
use adamantine_gui::library::turn_prompt_preview::TURN_PROMPT_PREVIEW_TOKENS_SELECTOR;
use adamantine_gui::library::world_book_editor::{
    ENTRY_DEPTH_SELECTOR, ENTRY_EXPAND_SELECTOR, ENTRY_ORDER_SELECTOR, NEW_ENTRY_SELECTOR,
    entry_row_selector, key_chip_selector,
};
use adamantine_gui::library::{
    CLOSE_SELECTOR, Kind, LIBRARY_SELECTOR, object_selector, rail_selector,
};
use adamantine_gui::new_chat::{
    NEW_CHAT_WIZARD_SELECTOR, WIZARD_CLOSE_SELECTOR, WIZARD_NEXT_SELECTOR,
};
use adamantine_gui::passkey_dialog::{CANCEL_PASSKEY_SELECTOR, CHANGE_PASSKEY_SELECTOR};
use adamantine_gui::settings_modal::{
    self, CHAT_WIDTH_SELECTOR, DEFAULT_PERSONA_SELECTOR, OPEN_PASSKEY_DIALOG_SELECTOR, Row,
    SEARCH_SELECTOR, SETTINGS_SELECTOR, Section, TEST_CONNECTION_SELECTOR,
    backup_point_date_selector, number_selector, prompt_expand_selector, restore_selector,
    section_selector, settings_row_selector,
};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_storage::db::Database;
use gpui::{
    Entity, Pixels, ScrollDelta, ScrollEvent, Size, TestAppContext, VisualTestContext, point, px,
    size,
};
use serde_json::json;
use uuid::Uuid;

use crate::support::*;

/// What a window draws around its content for its shadow where the desktop draws no frame. The
/// headless window has none, so the sizes here are without it.
const SHADOW: f32 = 40.;
const SMALLEST: Size<Pixels> = size(
    px(MIN_WINDOW_WIDTH - SHADOW),
    px(MIN_WINDOW_HEIGHT - SHADOW),
);
const NORMAL: Size<Pixels> = size(px(1200. - SHADOW), px(800. - SHADOW));
const GROUP_SIZE: usize = 8;
const OTHER_CHARACTERS: usize = 22;
const LORE_ENTRIES: usize = 12;
const BACKUP_POINTS: usize = 8;
/// The text of the file attached to the group's only message.
const ATTACHED: &str = "ships\nsail";
/// The least width a control can be used at.
const USABLE_WIDTH: Pixels = px(24.);

const KINDS: [Kind; 11] = [
    Kind::Character,
    Kind::Persona,
    Kind::SamplingPreset,
    Kind::InstructPreset,
    Kind::ContextPreset,
    Kind::ReasoningPreset,
    Kind::RegexRule,
    Kind::WorldBook,
    Kind::SystemPrompt,
    Kind::Macro,
    Kind::Theme,
];

/// A dialog as it is open: the controls that stay in its header and footer, and the ones that its
/// content may have to be scrolled to.
struct Layout {
    case: String,
    surface: &'static str,
    header: &'static [&'static str],
    footer: &'static [&'static str],
    content: Vec<&'static str>,
}

impl Layout {
    /// What cannot be reached, in words. Empty when the whole dialog can be used.
    fn problems(&self, visual: &mut VisualTestContext) -> Vec<String> {
        let surface = bounds_of(visual, self.surface);
        let fixed = |visual: &mut VisualTestContext| {
            let controls = self.header.iter().chain(self.footer);
            let placed: Vec<_> = controls
                .map(|&selector| (selector, rendered(visual, selector)))
                .collect();
            placed
        };
        let before = fixed(visual);
        let mut problems: Vec<String> = before
            .iter()
            .filter(|(_, bounds)| {
                bounds.is_none_or(|bounds| {
                    bounds.intersect(&surface) != bounds || bounds.size.width < USABLE_WIDTH
                })
            })
            .map(|(selector, bounds)| format!("{selector} at {bounds:?} leaves {surface:?}"))
            .collect();
        let Range {
            start: top,
            end: bottom,
        } = page_between(visual, self.surface, self.header, self.footer);
        for &control in &self.content {
            let Some(at) = scroll_into(visual, control, top, bottom) else {
                problems.push(format!("{control} is not drawn"));
                continue;
            };
            if at.bottom() > bottom || at.bottom() <= top {
                problems.push(format!(
                    "{control} at {at:?} stays out of {top:?}..{bottom:?}"
                ));
            }
            if at.left() < surface.left()
                || at.right() > surface.right()
                || at.size.width < USABLE_WIDTH
            {
                problems.push(format!("{control} at {at:?} is cut off by {surface:?}"));
            }
        }
        if fixed(visual) != before {
            problems.push("the header or the footer scrolls away".to_owned());
        }
        problems
            .into_iter()
            .map(|problem| format!("{}: {problem}", self.case))
            .collect()
    }
}

/// The part of the height of `surface` that the controls of its header and footer leave.
fn page_between(
    visual: &mut VisualTestContext,
    surface: &'static str,
    header: &[&'static str],
    footer: &[&'static str],
) -> Range<Pixels> {
    let surface = bounds_of(visual, surface);
    let top = (header
        .iter()
        .filter_map(|control| rendered(visual, control)))
    .fold(surface.top(), |top, bar| top.max(bar.bottom()));
    let bottom = (footer
        .iter()
        .filter_map(|control| rendered(visual, control)))
    .fold(surface.bottom(), |bottom, bar| bottom.min(bar.top()));
    top..bottom
}

/// Turns the wheel over the middle of `top..bottom`, in line with `selector`, until the end of
/// that control is between them or nothing moves any more. Returns where it is then.
fn scroll_into(
    visual: &mut VisualTestContext,
    selector: &'static str,
    top: Pixels,
    bottom: Pixels,
) -> Option<gpui::Bounds<Pixels>> {
    let mut at = rendered(visual, selector)?;
    loop {
        let overflow = if at.bottom() > bottom {
            bottom - at.bottom()
        } else if at.bottom() <= top {
            top - at.bottom() + at.size.height
        } else {
            return Some(at);
        };
        visual.simulate_event(ScrollEvent {
            position: point(at.center().x, (top + bottom) / 2.),
            delta: ScrollDelta::Pixels(point(px(0.), overflow)),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
        let moved = rendered(visual, selector)?;
        if moved == at {
            return Some(at);
        }
        at = moved;
    }
}

fn lore(number: usize) -> Entry {
    Entry {
        title: format!("Entry {number}"),
        keys: vec![format!("key {number}")],
        secondary_keys: Vec::new(),
        selective: false,
        content: "A story about the sea.".to_owned(),
        constant: false,
        enabled: true,
        order: 100,
        depth: 4,
        case_sensitive: false,
    }
}

/// The name, or its start, of the object each kind shows the details of, which the fixture stores.
fn stored_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Character => "Member 00",
        Kind::Persona => "Charles",
        Kind::SamplingPreset => "Warm",
        // Built in and edited, so it can be restored besides the rest.
        Kind::InstructPreset => "ChatML",
        Kind::ContextPreset => "Kept context",
        Kind::ReasoningPreset => "Kept reasoning",
        Kind::RegexRule => "test rule",
        Kind::WorldBook => "Atlas",
        Kind::SystemPrompt => "Narrator",
        Kind::Macro => "greeting",
        Kind::Theme => "paper",
    }
}

/// A group of eight among thirty characters with Charles as its persona, in a session of its own,
/// and an object of every kind called what [`stored_name`] says.
fn store_one_of_everything(db: &mut Database) -> anyhow::Result<()> {
    let characters: Vec<_> = (0..GROUP_SIZE + OTHER_CHARACTERS)
        .map(|number| {
            import_card(
                db,
                &BOB_CARD.replace(BOB_NAME, &format!("Member {number:02}")),
            )
        })
        .collect();
    let persona = import_persona(db, stored_name(Kind::Persona), "An inventor of engines.");
    let mut tree = MessageTree::default();
    let snapshot = build_snapshot_body("notes.md", ATTACHED);
    let file = tree.push(None, Message::new(Role::System, snapshot));
    tree.push(
        Some(file),
        Message::new(Role::User, "About my notes".to_owned()),
    );
    let group = Session {
        tree,
        characters: characters
            .into_iter()
            .take(GROUP_SIZE)
            .map(CharacterAttachment::new)
            .collect(),
        persona: Some(persona),
        ..Session::default()
    };
    let session = generate_session_id();
    db.insert_session(&session, &group, None)?;
    let summary = FileSummary::Done("It tells of the sea. ".repeat(60));
    db.store_file_summary(
        &session,
        &content_hash_hex(ATTACHED.as_bytes()),
        "notes.md",
        &summary,
    )?;
    store_preset(db, stored_name(Kind::SamplingPreset), 1.3);
    let mut chatml = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == stored_name(Kind::InstructPreset))
        .expect("ChatML is built in");
    chatml.preset.separator_sequence = "<edited>".to_owned();
    preset_store::save(db, chatml.id, &chatml.preset)?;
    let context = ContextPreset {
        name: stored_name(Kind::ContextPreset).to_owned(),
        ..ContextPreset::default()
    };
    preset_store::create(db, &context)?;
    let reasoning = ReasoningPreset {
        name: stored_name(Kind::ReasoningPreset).to_owned(),
        ..ReasoningPreset::default()
    };
    preset_store::create(db, &reasoning)?;
    regex_rules::create(db, &display_rule("sea", "ocean", RuleTarget::Assistant))?;
    db.insert_worldbook(&WorldBook {
        name: stored_name(Kind::WorldBook).to_owned(),
        entries: (0..LORE_ENTRIES).map(lore).collect(),
    })?;
    db.insert_system_prompt(
        Uuid::new_v4(),
        stored_name(Kind::SystemPrompt),
        "Tell the story.",
    )?;
    insert_macro(db, stored_name(Kind::Macro), "Hello {{user}}");
    write_theme(json!({ "name": stored_name(Kind::Theme), "mode": "light", "colors": {} }));
    Ok(())
}

/// Opens the app on [`store_one_of_everything`] with the group's session on show.
fn open_everything(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let startup = startup_after(|db| store_one_of_everything(db).expect("the objects are stored"));
    take_points(BACKUP_POINTS);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    activate_window(&mut visual);
    (view, visual)
}

fn resize(visual: &mut VisualTestContext, to: Size<Pixels>) {
    visual.simulate_resize(to);
    visual.run_until_parked();
}

/// The row of an object that goes by its name.
fn named_row(kind: Kind) -> String {
    match kind {
        Kind::Theme => theme_selector(stored_name(kind)),
        _ => macro_row_selector(stored_name(kind)),
    }
}

fn has_preview(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::InstructPreset | Kind::ContextPreset | Kind::ReasoningPreset
    )
}

/// The last control of what an editor of `kind` shows first.
fn last_fields(kind: Kind) -> Vec<&'static str> {
    match kind {
        Kind::Character => vec![CHARACTER_EDITOR_DEPTH_SELECTOR],
        Kind::Persona => vec!["persona-editor-description-expand"],
        Kind::SamplingPreset => vec![parameter_selector(Parameter::MaxTokens)],
        Kind::InstructPreset => vec![
            INSTRUCT_SEQUENCES_AS_STOP_STRINGS_SELECTOR,
            TURN_PROMPT_PREVIEW_TOKENS_SELECTOR,
        ],
        Kind::ContextPreset => vec![
            CONTEXT_EDITOR_EXPAND_SELECTOR,
            TURN_PROMPT_PREVIEW_TOKENS_SELECTOR,
        ],
        Kind::ReasoningPreset => vec![
            REASONING_EDITOR_SUFFIX_SELECTOR,
            TURN_PROMPT_PREVIEW_TOKENS_SELECTOR,
        ],
        Kind::RegexRule => vec![REGEX_EDITOR_PREVIEW_SELECTOR],
        Kind::WorldBook => vec![NEW_ENTRY_SELECTOR],
        Kind::SystemPrompt => vec!["system-prompt-editor-expand"],
        Kind::Macro => vec!["macro-editor-preview"],
        Kind::Theme => vec![leak(colour_group_selector("App colours"))],
    }
}

const EDITOR_HEADER: &[&str] = &[CLOSE_SELECTOR];
const EDITOR_FOOTER: &[&str] = &[EDITOR_CANCEL_SELECTOR, EDITOR_SAVE_SELECTOR];

/// Opens the Library on the details of the stored object of `kind`, in a window of the size
/// `window`.
fn show_details(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    kind: Kind,
    window: Size<Pixels>,
) {
    resize(visual, NORMAL);
    press_library_button(visual);
    settle_stored_work(visual);
    click(visual, leak(rail_selector(kind)));
    press(visual, filter_shortcut());
    type_into_focus(visual, stored_name(kind));
    press(visual, "down");
    let row = library(view, visual).read_with(visual, |library, _| {
        let card = library.selected_portrait().map(|card| card.uuid());
        match card.or_else(|| library.selected_row()) {
            Some(id) => object_selector(kind, id),
            None => named_row(kind),
        }
    });
    resize(visual, window);
    click(visual, leak(row));
}

/// The Library's details, editors and import page, one after another.
fn library_problems(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    window: Size<Pixels>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for kind in KINDS {
        show_details(view, visual, kind, window);
        let acts = [
            Act::Edit,
            Act::Duplicate,
            Act::Export,
            Act::Restore,
            Act::Delete,
        ]
        .map(|act| action(kind, act));
        let shown = acts
            .into_iter()
            .filter(|act| rendered(visual, act).is_some());
        let details = Layout {
            case: format!("{kind:?} details"),
            surface: LIBRARY_SELECTOR,
            header: &[CLOSE_SELECTOR],
            footer: Vec::leak(shown.collect()),
            content: Vec::new(),
        };
        assert!(details.footer.len() >= 3, "{kind:?} shows its actions");
        problems.extend(details.problems(visual));

        click(visual, action(kind, Act::Edit));
        settle_stored_work(visual);
        if has_preview(kind) {
            wait_until(visual, |visual| {
                rendered(visual, TURN_PROMPT_PREVIEW_TOKENS_SELECTOR).is_some()
            });
        }
        let editor = Layout {
            case: format!("{kind:?} editor"),
            surface: LIBRARY_SELECTOR,
            header: EDITOR_HEADER,
            footer: EDITOR_FOOTER,
            content: last_fields(kind),
        };
        problems.extend(editor.problems(visual));
        if kind == Kind::WorldBook {
            click(visual, leak(entry_row_selector(0)));
            let form = Layout {
                case: "World book entry".to_owned(),
                content: vec![
                    ENTRY_EXPAND_SELECTOR,
                    ENTRY_DEPTH_SELECTOR,
                    ENTRY_ORDER_SELECTOR,
                ],
                ..editor
            };
            problems.extend(form.problems(visual));
        }
        click(visual, CLOSE_SELECTOR);
    }
    problems
}

fn import_problems(visual: &mut VisualTestContext) -> Vec<String> {
    let names: Vec<_> = (0..9).map(|number| format!("card-{number}.json")).collect();
    let files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), DROPPED_CARD))
        .collect();
    let (_files, paths) = files_to_import(&files);
    press_library_button(visual);
    settle_stored_work(visual);
    let place = bounds_of(visual, LIBRARY_SELECTOR).center();
    drop_files(visual, place, &paths);
    let page = Layout {
        case: "import".to_owned(),
        surface: LIBRARY_SELECTOR,
        header: &[IMPORT_BACK_SELECTOR, CLOSE_SELECTOR],
        footer: &[IMPORT_COMMIT_SELECTOR],
        content: vec![leak(row_selector(8, 0))],
    };
    let problems = page.problems(visual);
    click(visual, CLOSE_SELECTOR);
    problems
}

fn settings_problems(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Vec<String> {
    open_settings(visual);
    settle_stored_work(visual);
    let newest = indexed_points_newest_first().remove(0);
    let point = [
        leak(backup_point_date_selector(&newest)),
        leak(restore_selector(&newest)),
    ];
    let last = |section| match section {
        Section::General => vec![DEFAULT_PERSONA_SELECTOR],
        Section::Connection => vec![TEST_CONNECTION_SELECTOR],
        Section::Appearance => vec![CHAT_WIDTH_SELECTOR],
        Section::Generation => vec![leak(prompt_expand_selector(PromptKind::SpeakerNudge))],
        Section::DataSecurity => {
            let ceiling = number_selector(NumberSetting::RebaseHardCeiling);
            point.into_iter().chain([ceiling]).collect()
        }
        Section::About => vec![leak(settings_row_selector(Row::UpdateChannel))],
    };
    let mut problems = Vec::new();
    for section in Section::ALL {
        click(visual, section_selector(section));
        if section == Section::DataSecurity {
            wait_until(visual, |visual| {
                listed_point_count(view, visual) == Some(BACKUP_POINTS)
            });
        }
        let page = Layout {
            case: format!("Settings {section:?}"),
            surface: SETTINGS_SELECTOR,
            header: &[settings_modal::CLOSE_SELECTOR, SEARCH_SELECTOR],
            footer: &[],
            content: last(section),
        };
        problems.extend(page.problems(visual));
    }
    click(visual, settings_modal::CLOSE_SELECTOR);
    problems
}

fn wizard_problems(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Vec<String> {
    open_wizard(view, visual);
    let step = |case: &str, content: Vec<&'static str>| Layout {
        case: format!("wizard {case}"),
        surface: NEW_CHAT_WIZARD_SELECTOR,
        header: &[WIZARD_CLOSE_SELECTOR],
        footer: &[WIZARD_NEXT_SELECTOR],
        content,
    };
    let mut problems = Vec::new();
    for number in 0..GROUP_SIZE {
        let name = format!("Member {number:02}");
        keys(visual, filter_shortcut());
        press(visual, SELECT_ALL_KEYS);
        type_text(visual, &name);
        click(visual, leak(new_chat_card(&name)));
    }
    keys(visual, filter_shortcut());
    press(visual, SELECT_ALL_KEYS);
    press(visual, "backspace");
    problems.extend(step("characters", vec![leak(new_chat_card("Member 00"))]).problems(visual));
    click(visual, WIZARD_NEXT_SELECTOR);
    let charles = leak(new_chat_persona(Some("Charles")));
    problems.extend(step("personas", vec![charles]).problems(visual));
    click(visual, WIZARD_NEXT_SELECTOR);
    problems.extend(step("group", group_controls()).problems(visual));
    click(visual, WIZARD_CLOSE_SELECTOR);
    problems
}

/// The controls at the ends of a full group's settings.
fn group_controls() -> Vec<&'static str> {
    vec![
        leak(talkativeness_slider_selector(GROUP_SIZE - 1)),
        speaker_mode_selector(ChatMode::Directed),
        SCENARIO_EXPAND_SELECTOR,
    ]
}

fn attachment_problems(visual: &mut VisualTestContext) -> Vec<String> {
    click(visual, leak(attachment_chip_selector(0, 0)));
    wait_until(visual, |visual| {
        rendered(visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR).is_some()
    });
    let viewer = Layout {
        case: "attachment".to_owned(),
        surface: "dialog-0",
        header: &[ATTACHMENT_VIEWER_NAME_SELECTOR],
        footer: &[
            ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR,
            ATTACHMENT_VIEWER_COPY_SELECTOR,
        ],
        content: vec![ATTACHMENT_VIEWER_TEXT_SELECTOR],
    };
    let problems = viewer.problems(visual);
    press(visual, "escape");
    problems
}

#[gpui::test]
async fn every_dialog_keeps_its_header_and_footer_and_scrolls_to_its_last_control(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_everything(cx);
    let session = open_id(&view, &visual).expect("a session is open");

    let mut problems = Vec::new();
    for (name, window) in [("smallest", SMALLEST), ("normal", NORMAL)] {
        let mut found = library_problems(&view, &mut visual, window);
        resize(&mut visual, window);
        found.extend(import_problems(&mut visual));
        found.extend(settings_problems(&view, &mut visual));
        // The wizard is opened from the start screen, which leaves the session.
        click_row(&mut visual, &session);
        found.extend(attachment_problems(&mut visual));
        found.extend(wizard_problems(&view, &mut visual));
        problems.extend(
            found
                .iter()
                .map(|problem| format!("{name} window, {problem}")),
        );
    }

    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[gpui::test]
async fn tab_brings_the_control_it_reaches_into_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_everything(cx);
    let visual = &mut visual;
    let assert_in_view = |visual: &mut VisualTestContext, control: String, page: Range<Pixels>| {
        let control = leak(control);
        let at = bounds_of(visual, control);
        assert!(
            page.start <= at.top() && at.bottom() <= page.end,
            "{control} at {at:?} is outside {page:?}"
        );
    };
    let editor_page = |visual: &mut VisualTestContext| {
        page_between(visual, LIBRARY_SELECTOR, EDITOR_HEADER, EDITOR_FOOTER)
    };

    resize(visual, SMALLEST);
    open_settings_at(visual, Section::DataSecurity);
    wait_until(visual, |visual| {
        listed_point_count(&view, visual) == Some(BACKUP_POINTS)
    });
    let page = page_between(
        visual,
        SETTINGS_SELECTOR,
        &[settings_modal::CLOSE_SELECTOR, SEARCH_SELECTOR],
        &[],
    );
    let points = indexed_points_newest_first();
    press_until_focused(visual, "tab", "Backup points");
    let first = bounds_of(visual, leak(backup_point_date_selector(&points[0])));
    assert!(page.contains(&first.top()), "{first:?} is outside {page:?}");
    press_until_focused(visual, "tab", "Restore");
    assert_in_view(visual, restore_selector(&points[0]), page);
    click(visual, settings_modal::CLOSE_SELECTOR);

    // The entries scroll with the page in a narrow window and in a list of their own in a wide one.
    let wide = size(NORMAL.width, SMALLEST.height);
    let last = LORE_ENTRIES - 1;
    for window in [wide, SMALLEST] {
        show_details(&view, visual, Kind::WorldBook, window);
        click(visual, action(Kind::WorldBook, Act::Edit));
        settle_stored_work(visual);
        let page = editor_page(visual);
        press_until_focused(visual, "tab", "Entry 0");
        press(visual, &["down"; LORE_ENTRIES - 1].join(" "));
        assert_in_view(visual, entry_row_selector(last), page.clone());
        let row = bounds_of(visual, leak(entry_row_selector(last)));
        visual.simulate_event(ScrollEvent {
            position: row.center(),
            delta: ScrollDelta::Pixels(point(px(0.), NORMAL.height)),
            ..ScrollEvent::default()
        });
        press_until_focused(visual, "shift-tab", "Name");
        press_until_focused(visual, "tab", &format!("Entry {last}"));
        assert_in_view(visual, entry_row_selector(last), page);
        if window == wide {
            click(visual, CLOSE_SELECTOR);
        }
    }

    press(visual, "enter");
    press_until_focused(visual, "tab", "Order");
    press_until_focused(visual, "shift-tab", &format!("Key key {last}"));
    let page = editor_page(visual);
    assert_in_view(visual, key_chip_selector(0), page);
}

#[gpui::test]
async fn the_passkey_form_keeps_its_buttons_and_the_close_button_in_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    resize(&mut visual, SMALLEST);

    let form = Layout {
        case: "passkey form".to_owned(),
        surface: SETTINGS_SELECTOR,
        header: &[settings_modal::CLOSE_SELECTOR],
        footer: &[CANCEL_PASSKEY_SELECTOR, CHANGE_PASSKEY_SELECTOR],
        content: Vec::new(),
    };
    assert_eq!(form.problems(&mut visual), Vec::<String>::new());
}
