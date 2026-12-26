//! What every question and passkey prompt does with the keyboard, and where its parts stand.

use std::cell::RefCell;
use std::rc::Rc;

use adamantine_app::{preset_store, regex_rules};
use adamantine_core::config::{Auth, AuthKind, Config};
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::preset::{InstructPreset, Stored, builtin_instruct_presets};
use adamantine_core::regex_rules::Target;
use adamantine_core::session::Session;
use adamantine_core::worldinfo::WorldBook;
use adamantine_gui::app_view::{AppView, FeedbackText};
use adamantine_gui::confirm::{
    self, CONFIRM_ACCEPT_SELECTOR, CONFIRM_BODY_SELECTOR, CONFIRM_CANCEL_SELECTOR,
    CONFIRM_ERROR_SELECTOR, CONFIRM_PASSKEY_SELECTOR, CONFIRM_PROGRESS_SELECTOR, Reported,
    UNSAVED_DISCARD_SELECTOR, Weight,
};
use adamantine_gui::keyboard::NEW_ITEM_KEYS;
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::items::macro_row_selector;
use adamantine_gui::library::theme_editor::THEME_EDITOR_RESET_COLOURS_SELECTOR;
use adamantine_gui::library::theme_list::theme_selector;
use adamantine_gui::library::{Kind, object_selector, rail_selector};
use adamantine_gui::passkey_dialog::{CHANGE_PASSKEY_SELECTOR, PASSKEY_DIALOG_ERROR_SELECTOR};
use adamantine_gui::screens::{
    FIRST_RUN_ERROR_SELECTOR, UNLOCK_ERROR_SELECTOR, said_line_selector,
};
use adamantine_gui::settings_modal::{
    EXPORT_DATABASE_SELECTOR, OPEN_PASSKEY_DIALOG_SELECTOR, REBUILD_INDEX_SELECTOR, Section,
    check_with_passkey_selector, restore_selector,
};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Background, Bounds, ClipboardItem, Entity, FocusHandle, Hsla, Pixels, TestAppContext,
    VisualTestContext, px, size,
};
use gpui_component::ActiveTheme as _;
use serde_json::json;
use uuid::Uuid;

use crate::restore::{rewind_to_before_the_preset_import, safety_copies};
use crate::support::*;
use crate::verify::open_with_an_archived_chain;

type Step = Box<dyn Fn(&mut VisualTestContext)>;

/// One question of the app.
struct Asked {
    title: &'static str,
    /// Goes from the chat to where the question is asked.
    go: Step,
    /// Asks it, again too after it was answered with Cancel. It panics once the question's work
    /// is done, as there is nothing left to ask about.
    ask: Step,
    /// How many places Tab visits.
    stops: usize,
    opening: Opening,
}

/// What has the focus when a question opens, and so what Enter does.
#[derive(Clone, Copy)]
enum Opening {
    Cancel,
    /// The passkey field, which is refused while it is empty.
    Passkey,
}

fn asked(
    title: &'static str,
    go: impl Fn(&mut VisualTestContext) + 'static,
    ask: impl Fn(&mut VisualTestContext) + 'static,
) -> Asked {
    Asked {
        title,
        go: Box::new(go),
        ask: Box::new(ask),
        stops: 2,
        opening: Opening::Cancel,
    }
}

/// A question about the object of `kind` that stands in `row` of the Library.
fn asked_in_library(
    title: &'static str,
    kind: Kind,
    row: String,
    ask: impl Fn(&mut VisualTestContext) + 'static,
) -> Asked {
    let row = leak(row);
    let go = move |visual: &mut VisualTestContext| {
        show_in_library(visual, kind);
        click(visual, row);
    };
    asked(title, go, ask)
}

fn show_in_library(visual: &mut VisualTestContext, kind: Kind) {
    press_library_button(visual);
    click(visual, leak(rail_selector(kind)));
}

fn press_delete(visual: &mut VisualTestContext) {
    press(visual, "delete");
}

fn question_open(visual: &mut VisualTestContext) -> bool {
    rendered(visual, CONFIRM_BODY_SELECTOR).is_some()
}

fn focused(visual: &mut VisualTestContext) -> FocusHandle {
    visual
        .update(|window, cx| window.focused(cx))
        .expect("something has the focus")
}

/// Checks that Tab visits `stops` places and comes back to where it began, and that Shift+Tab
/// visits them the other way round.
fn assert_tab_order(visual: &mut VisualTestContext, stops: usize, what: &str) {
    let start = focused(visual);
    let mut walk = |key: &str| {
        (0..stops)
            .map(|_| {
                press(visual, key);
                focused(visual)
            })
            .collect::<Vec<_>>()
    };
    let forwards = walk("tab");
    let backwards = walk("shift-tab");
    for (index, place) in forwards.iter().enumerate() {
        assert!(!forwards[..index].contains(place), "{what}: place {index}");
    }
    let ([others @ .., end], [others_back @ .., end_back]) = (&*forwards, &*backwards) else {
        panic!("{what}: Tab visits something");
    };
    assert!(*end == start && *end_back == start, "{what}: comes round");
    assert!(
        others.iter().eq(others_back.iter().rev()),
        "{what}: Shift+Tab goes back"
    );
}

/// Closes whatever is open, giving up the drafts in it.
fn back_to_the_chat(visual: &mut VisualTestContext) {
    for _ in 0..8 {
        if rendered(visual, UNSAVED_DISCARD_SELECTOR).is_some() {
            click(visual, UNSAVED_DISCARD_SELECTOR);
        } else if dialog_open(visual) {
            press(visual, "escape");
        } else {
            return;
        }
    }
    panic!("a dialog stays open");
}

fn assert_keys(
    visual: &mut VisualTestContext,
    shown: &RefCell<Vec<FeedbackText>>,
    questions: &[Asked],
) {
    for question in questions {
        let title = question.title;
        (question.go)(visual);
        let ask = |visual: &mut VisualTestContext| {
            (question.ask)(visual);
            wait_until(visual, |visual| {
                question_open(visual) && last_title(shown) == Some(title)
            });
        };

        let beneath = focused(visual);
        ask(visual);
        let opened_on = focused(visual);
        // As work does that ends beneath the question and moves the focus on.
        visual.update(|window, cx| window.focus(&beneath, cx));
        visual.run_until_parked();
        assert!(focused(visual) == opened_on, "{title}: keeps the focus");
        assert_tab_order(visual, question.stops, title);
        activate_focused(visual);
        match question.opening {
            Opening::Cancel => {
                assert!(!question_open(visual), "{title}: Enter presses Cancel");
                ask(visual);
            }
            Opening::Passkey => {
                assert!(question_open(visual), "{title}: no passkey is typed");
                assert!(rendered(visual, CONFIRM_ERROR_SELECTOR).is_some());
                assert!(focused(visual) == opened_on, "{title}: still in the field");
            }
        }
        press(visual, "escape");
        assert!(!question_open(visual), "{title}: Escape answers Cancel");

        ask(visual);
        press(visual, "escape");
        back_to_the_chat(visual);
    }
}

fn last_title(shown: &RefCell<Vec<FeedbackText>>) -> Option<&'static str> {
    shown.borrow().iter().rev().find_map(|text| match text {
        FeedbackText::Question { title, .. } => Some(*title),
        _ => None,
    })
}

#[gpui::test]
async fn every_question_opens_on_cancel_and_takes_the_same_keys(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    rewind_to_before_the_preset_import();
    take_points(1);
    let older = indexed_points_newest_first().remove(0);

    let mut db = stored_database();
    let members = [ADA_CARD, BOB_CARD].map(|card| import_card(&db, card));
    import_persona(&db, CHARLES_NAME, "An inventor of engines.");
    let group = adamantine_core::session::generate_session_id();
    let session = Session {
        characters: members.map(CharacterAttachment::new).into(),
        ..Session::default()
    };
    db.insert_session(&group, &session, None)
        .expect("the group is stored");
    let prompt = Uuid::new_v4();
    db.insert_system_prompt(prompt, "Alpha", "Talk.")
        .expect("the prompt is stored");
    let chatml = chatml();
    let edited = InstructPreset {
        separator_sequence: "<sep>".to_owned(),
        ..chatml.preset
    };
    preset_store::save(&db, chatml.id, &edited).expect("the preset is edited");
    let book = db
        .insert_worldbook(&WorldBook {
            name: "Coastline".to_owned(),
            entries: Vec::new(),
        })
        .expect("the book is stored");
    let creative = store_preset(&db, "Creative", 1.3);
    let rule = regex_rules::create(&db, &display_rule("a", "b", Target::User))
        .expect("the rule is stored");
    drop(db);
    store_macro("hello", "Hello");
    write_theme(json!({"name": "Paper", "mode": "light", "colors": {"background": "#123456"}}));
    take_points(2);
    std::fs::remove_file(point_file(2)).expect("a point's file is removed");

    let config = Config {
        auth: Auth::Bearer {
            token: BEARER_TOKEN.to_owned(),
        },
        ..Config::default()
    };
    let (view, mut visual) = open_chatting_configured(cx, config, "http://127.0.0.1:9/v1", startup);
    visual.simulate_resize(size(px(WIDE_WINDOW), px(720.)));
    let (_files, cards) = files_to_import(&[("ada.json", ADA_CARD)]);
    let (_copy_dir, copy) = plaintext_copy_with_session("copied", "From the file");

    let preset_row = object_selector(Kind::InstructPreset, chatml.id);
    let data_security = |visual: &mut VisualTestContext| {
        open_settings_at(visual, Section::DataSecurity);
    };
    let questions = [
        asked("Delete session", |_| {}, {
            let (view, group) = (view.clone(), group.clone());
            move |visual| ask_to_delete(&view, visual, &group)
        }),
        asked_in_library(
            "Delete character",
            Kind::Character,
            library_card(Kind::Character, ADA_NAME),
            press_delete,
        ),
        asked_in_library(
            "Delete persona",
            Kind::Persona,
            library_card(Kind::Persona, CHARLES_NAME),
            press_delete,
        ),
        asked_in_library(
            "Delete World book",
            Kind::WorldBook,
            object_selector(Kind::WorldBook, book),
            press_delete,
        ),
        asked_in_library(
            "Delete system prompt",
            Kind::SystemPrompt,
            object_selector(Kind::SystemPrompt, prompt),
            press_delete,
        ),
        asked_in_library(
            "Delete preset",
            Kind::SamplingPreset,
            object_selector(Kind::SamplingPreset, creative),
            press_delete,
        ),
        asked_in_library(
            "Delete preset",
            Kind::InstructPreset,
            preset_row.clone(),
            press_delete,
        ),
        asked_in_library(
            "Restore built-in preset",
            Kind::InstructPreset,
            preset_row,
            |visual| click(visual, action(Kind::InstructPreset, Act::Restore)),
        ),
        asked_in_library(
            "Delete rule",
            Kind::RegexRule,
            object_selector(Kind::RegexRule, rule),
            press_delete,
        ),
        asked_in_library(
            "Delete macro",
            Kind::Macro,
            macro_row_selector("hello"),
            press_delete,
        ),
        asked_in_library(
            "Delete theme",
            Kind::Theme,
            theme_selector("Paper"),
            press_delete,
        ),
        asked(
            "Reset all colours",
            |visual| {
                show_in_library(visual, Kind::Theme);
                click(visual, theme_row("Paper"));
                click(visual, action(Kind::Theme, Act::Edit));
            },
            |visual| click(visual, THEME_EDITOR_RESET_COLOURS_SELECTOR),
        ),
        Asked {
            stops: 3,
            ..asked(
                "Unsaved changes",
                |visual| {
                    show_in_library(visual, Kind::SamplingPreset);
                    press(visual, NEW_ITEM_KEYS);
                    type_text(visual, "Kept");
                },
                |visual| press(visual, "escape"),
            )
        },
        asked(
            "Replace item",
            {
                let view = view.clone();
                move |visual| {
                    let position = somewhere_in_the_window(visual);
                    drop_files(visual, position, &cards);
                    import_rows(&view, visual);
                }
            },
            |visual| choose_replace(visual, 0, 0),
        ),
        asked(
            "Delete saved credentials",
            |visual| open_settings_at(visual, Section::Connection),
            |visual| choose_auth(visual, AuthKind::None),
        ),
        asked("Replace the backup index", data_security, |visual| {
            click(visual, REBUILD_INDEX_SELECTOR)
        }),
        asked("Replace database", data_security, move |visual| {
            ask_to_replace_with(visual, &copy)
        }),
        asked("Restore backup point", show_points(&view), {
            let restore = leak(restore_selector(&older));
            move |visual| click(visual, restore)
        }),
        asked("Discard newer data", show_points(&view), {
            let restore = leak(restore_selector(&older));
            move |visual| {
                click(visual, restore);
                click(visual, CONFIRM_ACCEPT_SELECTOR);
            }
        }),
    ];

    assert_keys(&mut visual, &shown, &questions);
    assert_eq!(safety_copies(), 0, "no Enter replaced or restored anything");
}

/// Opens Settings with every listed backup point in view.
fn show_points(view: &Entity<AppView>) -> impl Fn(&mut VisualTestContext) + 'static {
    let view = view.clone();
    move |visual| {
        open_settings_at(visual, Section::DataSecurity);
        show_listed_points(&view, visual, 3);
    }
}

fn chatml() -> Stored<InstructPreset> {
    builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
}

#[gpui::test]
async fn the_questions_of_an_encrypted_directory_take_the_same_keys(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, [base, ..]) = open_with_an_archived_chain(cx);
    let out = tempfile::tempdir().expect("a folder to save in");
    let copy = out.path().join("copy.sqlite");
    let questions = [
        asked(
            "Export database",
            |visual| open_settings_at(visual, Section::DataSecurity),
            {
                let view = view.clone();
                move |visual| {
                    wait_until(visual, |visual| {
                        view.read_with(visual, |view, _| view.data_operations().running())
                            .is_none()
                    });
                    click(visual, EXPORT_DATABASE_SELECTOR);
                    answer_save_dialog(visual, Some(copy.clone()));
                }
            },
        ),
        Asked {
            stops: 3,
            ..asked("Restore backup point", show_points(&view), {
                let restore = leak(restore_selector(&base));
                move |visual| click(visual, restore)
            })
        },
        Asked {
            stops: 3,
            opening: Opening::Passkey,
            ..asked("Check with its passkey", show_points(&view), {
                let check = leak(check_with_passkey_selector(&base));
                move |visual| click(visual, check)
            })
        },
    ];

    assert_keys(&mut visual, &shown, &questions);
    assert!(!out.path().join("copy.sqlite").exists());
}

/// Asks `body` in `window` with the passkey field and weight of `kind`, and returns what its
/// confirmed work was handed, once for every time it started.
fn ask_directly(
    visual: &mut VisualTestContext,
    kind: Option<Weight>,
    body: &str,
) -> Rc<RefCell<Vec<Reported>>> {
    let started = Rc::new(RefCell::new(Vec::new()));
    let starts = started.clone();
    let confirmed = move |question, _: &mut _, _: &mut _| starts.borrow_mut().push(question);
    visual.update(|window, cx| match kind {
        Some(weight) => {
            confirm::with_passkey(
                "Question",
                body.to_owned(),
                "Go on",
                weight,
                window,
                cx,
                confirmed,
            );
        }
        None => {
            confirm::destructive_reported(
                "Question",
                body.to_owned(),
                "Go on",
                window,
                cx,
                confirmed,
            );
        }
    });
    visual.run_until_parked();
    started
}

#[gpui::test]
async fn a_working_question_takes_no_key_and_nothing_in_it_moves(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let long = "Everything this question is about is named here. ".repeat(60);
    let reason = "The work did not start, for a reason longer than its line. ".repeat(4);

    for window in [
        size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)),
        size(px(WIDE_WINDOW), px(800.)),
    ] {
        visual.simulate_resize(window);
        for (kind, body) in [
            (None, "Short."),
            (None, &long),
            (Some(Weight::Destroys), "Short."),
            (Some(Weight::Destroys), &long),
            (Some(Weight::Harmless), &long),
        ] {
            let started = ask_directly(&mut visual, kind, body);
            let parts = [
                CONFIRM_BODY_SELECTOR,
                CONFIRM_PASSKEY_SELECTOR,
                CONFIRM_CANCEL_SELECTOR,
                CONFIRM_ACCEPT_SELECTOR,
            ];
            let places = |visual: &mut VisualTestContext| parts.map(|part| rendered(visual, part));
            let asking = places(&mut visual);
            let accept = asking[3].expect("the main button is drawn");
            assert!(accept.bottom() <= window.height && accept.right() <= window.width);
            if kind.is_some() {
                click(&mut visual, CONFIRM_PASSKEY_SELECTOR);
                type_into_focus(&mut visual, PASSKEY);
                activate_focused(&mut visual);
            } else {
                click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
            }
            assert_eq!(started.borrow().len(), 1);
            assert_eq!(
                rendered(&mut visual, CONFIRM_PROGRESS_SELECTOR).is_some(),
                kind.is_some()
            );

            activate_focused(&mut visual);
            keys(&mut visual, "escape tab");
            activate_focused(&mut visual);
            click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
            assert_eq!(started.borrow().len(), 1, "it works once");
            assert_eq!(places(&mut visual), asking, "while it works");

            let question = started.borrow()[0].clone();
            let taken = visual.update(|window, cx| {
                let taken = question.take_passkey(window, cx);
                question.refuse(reason.clone(), window, cx);
                taken
            });
            draw_next_frame(&mut visual);
            assert_eq!(taken.as_deref().map(String::as_str), kind.map(|_| PASSKEY));
            assert_eq!(places(&mut visual), asking, "after it was refused");
            assert!(rendered(&mut visual, CONFIRM_ERROR_SELECTOR).is_some());
            let with_details = 3 + usize::from(kind.is_some());
            if kind.is_none() {
                press(&mut visual, "tab");
            }
            assert_tab_order(&mut visual, with_details, "after it was refused");
            if kind.is_some() {
                activate_focused(&mut visual);
                assert_eq!(started.borrow().len(), 1, "the field is empty again");
                type_into_focus(&mut visual, PASSKEY);
            }
            click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
            assert_eq!(started.borrow().len(), 2);

            visual.update(|window, cx| question.fail(reason.clone(), window, cx));
            assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
            assert_eq!(rendered(&mut visual, CONFIRM_BODY_SELECTOR), asking[0]);
            if kind.is_some() {
                click(&mut visual, CONFIRM_PASSKEY_SELECTOR);
            }
            activate_focused(&mut visual);
            assert!(!question_open(&mut visual), "Enter presses Close");
        }
    }
}

#[gpui::test]
async fn a_passkey_leaves_its_field_for_the_work_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let started = ask_directly(&mut visual, Some(Weight::Harmless), "Short.");
    type_into_focus(&mut visual, PASSKEY);
    visual.write_to_clipboard(ClipboardItem::new_string("before".to_owned()));
    press(&mut visual, SELECT_ALL_KEYS);
    press(&mut visual, COPY_KEYS);
    assert_eq!(
        visual.read_from_clipboard().and_then(|item| item.text()),
        Some("before".to_owned()),
        "the field is masked, so it is not copied"
    );

    activate_focused(&mut visual);
    let question = started.borrow()[0].clone();
    let [taken, again] = [(); 2].map(|()| {
        visual
            .update(|window, cx| question.take_passkey(window, cx))
            .expect("the question is open")
    });
    assert_eq!(taken.as_str(), PASSKEY);
    assert!(again.is_empty());

    visual.update(|window, cx| question.refuse("Wrong.", window, cx));
    press(&mut visual, "secondary-z");
    activate_focused(&mut visual);
    assert_eq!(started.borrow().len(), 1, "undo brings nothing back");
}

/// Checks a form that opens on its first passkey field, where Tab visits `stops` places and
/// `line` stays as it is when `reason`, the line for what is wrong, shows.
fn assert_form_keys(
    visual: &mut VisualTestContext,
    stops: usize,
    line: &'static str,
    reason: &'static str,
) {
    let opened_on = focused(visual);
    assert_tab_order(visual, stops, line);
    let kept = bounds_of(visual, line);
    assert_eq!(rendered(visual, reason), None);

    activate_focused(visual);
    wait_until(visual, |visual| rendered(visual, reason).is_some());

    assert!(focused(visual) == opened_on, "{line}: still in the field");
    assert_eq!(bounds_of(visual, line), kept);
}

#[gpui::test]
async fn the_passkey_forms_submit_on_enter_and_refuse_an_empty_field_in_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, first_run_startup());
    assert_form_keys(
        &mut visual,
        4,
        FIRST_RUN_ERROR_SELECTOR,
        leak(said_line_selector(FIRST_RUN_ERROR_SELECTOR)),
    );
    keys(&mut visual, "escape");
    assert!(rendered(&mut visual, FIRST_RUN_ERROR_SELECTOR).is_some());

    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert_form_keys(
        &mut visual,
        2,
        UNLOCK_ERROR_SELECTOR,
        leak(said_line_selector(UNLOCK_ERROR_SELECTOR)),
    );
    keys(&mut visual, "escape");
    assert!(rendered(&mut visual, UNLOCK_ERROR_SELECTOR).is_some());

    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    assert_form_keys(
        &mut visual,
        6,
        CHANGE_PASSKEY_SELECTOR,
        PASSKEY_DIALOG_ERROR_SELECTOR,
    );
    keys(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, PASSKEY_DIALOG_ERROR_SELECTOR), None);
}

/// Where among the quads drawn, from the lowest up, the last one is that fills `area` with `fill`.
fn drawn_at(visual: &mut VisualTestContext, area: Bounds<Pixels>, fill: Hsla) -> Option<usize> {
    draw_again(visual);
    visual.update(|window, _| {
        let area = area.scale(window.scale_factor());
        let fill = Background::from(fill);
        window
            .painted_quads()
            .into_iter()
            .rposition(|quad| quad.bounds == area && quad.background == fill)
    })
}

#[gpui::test]
async fn a_question_over_the_library_dims_it_and_moves_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    visual.update(|_, cx| cx.set_reduce_motion(true));
    let (surface, dim) = visual.update(|_, cx| (cx.theme().background, cx.theme().overlay));
    click(&mut visual, leak(library_card(Kind::Character, ADA_NAME)));

    for window in [size(px(1200.), px(800.)), size(px(520.), px(400.))] {
        visual.simulate_resize(window);
        let library = bounds_of(&mut visual, "dialog-0");
        assert_eq!(drawn_at(&mut visual, library, dim), None);

        press(&mut visual, "delete");

        assert_eq!(bounds_of(&mut visual, "dialog-0"), library);
        let below = drawn_at(&mut visual, library, surface).expect("the Library is drawn");
        let dimmed = drawn_at(&mut visual, library, dim).expect("the Library is dimmed");
        let question = bounds_of(&mut visual, "dialog-1");
        let above = drawn_at(&mut visual, question, surface).expect("the question is drawn");
        assert!(
            below < dimmed && dimmed < above,
            "{below} {dimmed} {above} in {window:?}"
        );

        press(&mut visual, "escape");
        assert_eq!(drawn_at(&mut visual, library, dim), None);
    }
}
