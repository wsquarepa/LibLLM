//! The Server template match: the docked banner about the loaded model's chat template, Switch,
//! Compare, Dismiss and Open instruct presets, the toast under Always, and the Settings ›
//! Generation rows that decide how the app acts and forget dismissals.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_core::config::{Config, ServerTemplateMatch};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::preset::PresetKind;
use adamantine_core::preset::{DEFAULT_INSTRUCT_PRESET_ID, builtin_instruct_presets};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, ModelStatus};
use adamantine_gui::chat_view::{
    COMMAND_NOTE_SELECTOR, COMPOSER_CARD_SELECTOR, DOCKED_BANNER_SELECTOR, MESSAGE_LIST_SELECTOR,
    TEMPLATE_COMPARE_SELECTOR, TEMPLATE_DISMISS_SELECTOR, TEMPLATE_OPEN_PRESETS_SELECTOR,
    TEMPLATE_SWITCH_SELECTOR, UNANSWERED_SELECTOR, WHO_SPEAKS_NEXT_STATUS_SELECTOR,
    speaker_choice_selector,
};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::library::instruct_editor::InstructEditor;
use adamantine_gui::library::turn_prompt_preview::PreviewSourceKind;
use adamantine_gui::library::{Kind, object_selector};
use adamantine_gui::settings_modal::{
    FORGET_DISMISSED_TEMPLATES_SELECTOR, Row, SERVER_TEMPLATE_MATCH_SELECTOR, Section,
    preset_option_selector, preset_select_selector, server_template_match_option_selector,
    settings_row_selector,
};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{Background, Bounds, Entity, Pixels, TestAppContext, VisualTestContext, px, size};
use gpui_component::ActiveTheme as _;
use serde_json::json;
use tokio::runtime::Runtime;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::*;

const CHATML_TEMPLATE: &str = "{% for message in messages %}<|im_start|>{{ message['role'] }}\n\
    {{ message['content'] }}<|im_end|>\n{% endfor %}\
    {% if add_generation_prompt %}<|im_start|>assistant\n{% endif %}";
/// ChatML with a longer assistant header: closest to ChatML without matching it.
const NEAR_CHATML_TEMPLATE: &str = "{% for message in messages %}<|im_start|>{{ message['role'] }}\n\
    {{ message['content'] }}<|im_end|>\n{% endfor %}\
    {% if add_generation_prompt %}<|im_start|>the_assistant\n{% endif %}";
const UNLIKE_ANY_TEMPLATE: &str = "{% for message in messages %}@@{{ message['content'] }}@@\
    {% endfor %}";

fn builtin_instruct(name: &str) -> Uuid {
    builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == name)
        .expect("the preset is built in")
        .id
}

fn chatml() -> Uuid {
    builtin_instruct("ChatML")
}

/// A server whose loaded model has `template` as its chat template.
fn template_server(runtime: &Runtime, template: &str) -> MockServer {
    let server = runtime.block_on(MockServer::start());
    mock_models(runtime, &server, models_response());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "chat_template": template,
                "default_generation_settings": { "n_ctx": 4096 },
            })))
            .mount(&server),
    );
    server
}

/// Props that report ChatML for the first probe of the server, the context size and the
/// template requests, and no template after.
fn mount_props_reporting_the_template_first(runtime: &Runtime, server: &MockServer) {
    runtime.block_on(async {
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "chat_template": CHATML_TEMPLATE,
                "default_generation_settings": { "n_ctx": 4096 },
            })))
            .up_to_n_times(2)
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "default_generation_settings": { "n_ctx": 4096 },
            })))
            .mount(server)
            .await;
    });
}

fn matching(mode: ServerTemplateMatch) -> Config {
    Config {
        server_template_match: mode,
        ..Config::default()
    }
}

/// Opens a stored chat against a server reporting `template`, with `config`.
fn open_chat_against(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    template: &str,
    config: Config,
) -> (Entity<AppView>, VisualTestContext, MockServer) {
    let server = template_server(runtime, template);
    let (view, visual, _) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[(Role::User, "Hello")],
    );
    (view, visual, server)
}

fn banner_text(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.template_banner())
}

fn wait_for_banner(view: &Entity<AppView>, visual: &mut VisualTestContext) -> String {
    wait_until(visual, |visual| banner_text(view, visual).is_some());
    banner_text(view, visual).expect("the banner is shown")
}

/// Whether the button `selector` names is filled with the primary button colour.
fn is_primary(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    let bounds = bounds_of(visual, selector);
    let primary = visual.update(|_, cx| cx.theme().button_primary);
    fill_of(visual, bounds) == Some(primary.into())
}

fn instruct_default() -> Option<String> {
    saved_config().instruct_preset
}

/// Waits until the server has been asked for its props `count` times and the template match
/// those requests started has been applied.
fn wait_for_template_match(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    runtime: &Runtime,
    server: &MockServer,
    count: usize,
) {
    wait_until(visual, |visual| {
        props_requests(runtime, server) >= count && !template_match_busy(view, visual)
    });
}

fn template_match_busy(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| {
        view.server_template_fetching() || view.work_busy()
    })
}

fn props_requests(runtime: &Runtime, server: &MockServer) -> usize {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/props")
        .count()
}

#[gpui::test]
async fn a_confident_match_is_offered_and_switch_makes_it_the_instruct_default(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );

    let text = wait_for_banner(&view, &mut visual);

    assert_eq!(
        text,
        "The loaded model's chat template matches ChatML; you are using Mistral V3-Tekken."
    );
    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
    assert!(rendered(&mut visual, TEMPLATE_COMPARE_SELECTOR).is_none());
    assert!(rendered(&mut visual, TEMPLATE_DISMISS_SELECTOR).is_some());
    assert!(is_primary(&mut visual, TEMPLATE_SWITCH_SELECTOR));

    click(&mut visual, TEMPLATE_SWITCH_SELECTOR);

    assert_eq!(instruct_default(), Some(chatml().to_string()));
    assert_eq!(banner_text(&view, &visual), None);
    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_none());
}

#[gpui::test]
async fn choosing_the_match_in_settings_takes_its_banner_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    mount_props_reporting_the_template_first(&runtime, &server);
    let (view, mut visual, _) = open_chat_configured(
        cx,
        matching(ServerTemplateMatch::Ask),
        &mock_backend_url(&server),
        &[(Role::User, "Hello")],
    );
    wait_for_banner(&view, &mut visual);
    open_settings_at(&mut visual, Section::Generation);

    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(chatml()),
    );

    wait_until(&mut visual, |visual| {
        banner_text(&view, visual).is_none() && !template_match_busy(&view, visual)
    });
}

#[gpui::test]
async fn another_preset_chosen_while_the_server_is_away_is_named_on_the_banner(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    runtime.block_on(async {
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "chat_template": CHATML_TEMPLATE,
                "default_generation_settings": { "n_ctx": 4096 },
            })))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
    });
    let (view, mut visual, _) = open_chat_configured(
        cx,
        matching(ServerTemplateMatch::Ask),
        &mock_backend_url(&server),
        &[(Role::User, "Hello")],
    );
    wait_for_banner(&view, &mut visual);
    wait_for_backend_probe(&view, &mut visual);
    open_settings_at(&mut visual, Section::Generation);

    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(builtin_instruct("Llama 3 Instruct")),
    );

    let expected =
        "The loaded model's chat template matches ChatML; you are using Llama 3 Instruct.";
    wait_until(&mut visual, |visual| {
        banner_text(&view, visual).as_deref() == Some(expected)
            && !template_match_busy(&view, visual)
    });
    assert_eq!(props_requests(&runtime, &server), 2);
}

/// Opens a chat under Ask against a server whose first model reports ChatML, waits for its
/// banner, then makes the server report another model, whose props `mount_later_props` mounts
/// after the first two props requests, and waits until that model is matched.
fn swap_models(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    mount_later_props: impl FnOnce(&MockServer),
) -> (Entity<AppView>, VisualTestContext) {
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(async {
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(models_response())
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "swapped" }] })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "chat_template": CHATML_TEMPLATE,
                "default_generation_settings": { "n_ctx": 4096 },
            })))
            .up_to_n_times(2)
            .mount(&server)
            .await;
    });
    mount_later_props(&server);
    let answering = Arc::new(AtomicBool::new(true));
    let still_answering = answering.clone();
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(move |request: &wiremock::Request| {
                if still_answering.load(Ordering::SeqCst) {
                    counted_words(request, 100)
                } else {
                    ResponseTemplate::new(500)
                }
            })
            .mount(&server),
    );
    let (view, mut visual, _) = open_chat_configured(
        cx,
        matching(ServerTemplateMatch::Ask),
        &mock_backend_url(&server),
        &[(Role::User, "Hello")],
    );
    wait_for_banner(&view, &mut visual);
    wait_for_backend_probe(&view, &mut visual);

    // A count the tokenizer refuses makes the next count probe the server again, which now
    // reports another model.
    answering.store(false, Ordering::SeqCst);
    type_message(&mut visual, "hello");
    wait_for_strip(&view, &mut visual, |strip| {
        strip_count(strip).is_some_and(|count| count < 100)
    });
    answering.store(true, Ordering::SeqCst);
    visual.simulate_input(" again");
    wait_until(&mut visual, |visual| {
        visual.executor().advance_clock(COUNT_PAUSE);
        matches!(backend(&view, visual).model, ModelStatus::Ready(ref model) if model == "swapped")
            && !template_match_busy(&view, visual)
    });
    (view, visual)
}

/// Mounts props that report `template`, or no template for `None`, after the first two.
fn later_props(runtime: &Runtime, template: Option<&'static str>) -> impl FnOnce(&MockServer) {
    move |server| {
        let body = match template {
            Some(template) => json!({
                "chat_template": template,
                "default_generation_settings": { "n_ctx": 4096 },
            }),
            None => json!({ "default_generation_settings": { "n_ctx": 4096 } }),
        };
        runtime.block_on(
            Mock::given(method("GET"))
                .and(path("/props"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(server),
        );
    }
}

#[gpui::test]
async fn a_model_swap_to_a_model_without_a_template_takes_the_banner_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, visual) = swap_models(cx, &runtime, later_props(&runtime, None));

    assert_eq!(banner_text(&view, &visual), None);
}

#[gpui::test]
async fn a_model_swap_matches_the_new_models_template(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, visual) = swap_models(
        cx,
        &runtime,
        later_props(&runtime, Some(UNLIKE_ANY_TEMPLATE)),
    );

    assert_eq!(
        banner_text(&view, &visual).as_deref(),
        Some("The loaded model's chat template matches no instruct preset.")
    );
}

#[gpui::test]
async fn under_always_the_setting_as_saved_when_the_template_arrives_decides(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let server = template_server(&runtime, CHATML_TEMPLATE);
    let held = HeldReplies::start(&runtime, &server, |request| {
        request.starts_with("GET /props ")
    });
    let (view, mut visual, _) = open_chat_configured(
        cx,
        matching(ServerTemplateMatch::Always),
        &held.api_url,
        &[(Role::User, "Hello")],
    );
    wait_until(&mut visual, |_| props_requests(&runtime, &server) >= 2);
    open_settings_at(&mut visual, Section::Generation);
    click_in_settings(&mut visual, SERVER_TEMPLATE_MATCH_SELECTOR);
    click(
        &mut visual,
        server_template_match_option_selector(ServerTemplateMatch::Ask),
    );
    keys(&mut visual, "escape");

    held.release();
    wait_for_template_match(&view, &mut visual, &runtime, &server, 2);

    assert_eq!(instruct_default(), None, "nothing is switched under Ask");
    assert!(banner_text(&view, &visual).is_some());
}

#[gpui::test]
async fn a_best_guess_states_its_similarity_and_compare_opens_the_presets_editor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        NEAR_CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );

    let text = wait_for_banner(&view, &mut visual);

    let prefix = "The loaded model's chat template is closest to ChatML (";
    let suffix = "% similar); you are using Mistral V3-Tekken.";
    assert!(text.starts_with(prefix) && text.ends_with(suffix), "{text}");
    let percent: u8 = text[prefix.len()..text.len() - suffix.len()]
        .parse()
        .expect("the similarity is a whole percentage");
    assert!((85..98).contains(&percent), "{percent}");
    assert!(
        !is_primary(&mut visual, TEMPLATE_SWITCH_SELECTOR),
        "a guess is not pressed on the user"
    );

    allow_library_reads(&visual);
    click(&mut visual, TEMPLATE_COMPARE_SELECTOR);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            view.library()
                .is_some_and(|library| library.read(cx).editor::<InstructEditor>().is_some())
        })
    });

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Instruct presets / ChatML")
    );
    assert_eq!(instruct_default(), None, "Compare switches nothing");
    let preview = view.read_with(&visual, |view, cx| {
        let library = view.library().expect("the Library is open").read(cx);
        let editor = library
            .editor::<InstructEditor>()
            .expect("the editor is open");
        editor.read(cx).form().preview().clone()
    });
    wait_for_turn_prompt_preview(&mut visual, &preview, |source, text| {
        source == Some(PreviewSourceKind::CurrentChat)
            && text.contains("<|im_start|>user\nHello<|im_end|>")
    });
}

#[gpui::test]
async fn a_template_like_no_preset_offers_the_instruct_presets(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        UNLIKE_ANY_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );

    let text = wait_for_banner(&view, &mut visual);

    assert_eq!(
        text,
        "The loaded model's chat template matches no instruct preset."
    );
    assert!(rendered(&mut visual, TEMPLATE_SWITCH_SELECTOR).is_none());
    assert!(!is_primary(&mut visual, TEMPLATE_OPEN_PRESETS_SELECTOR));

    allow_library_reads(&visual);
    click(&mut visual, TEMPLATE_OPEN_PRESETS_SELECTOR);
    let default_row = leak(object_selector(
        Kind::InstructPreset,
        DEFAULT_INSTRUCT_PRESET_ID,
    ));
    wait_until(&mut visual, |visual| {
        rendered(visual, default_row).is_some()
    });
}

#[gpui::test]
async fn dismiss_closes_the_banner_and_the_template_is_not_offered_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );
    wait_for_banner(&view, &mut visual);

    click(&mut visual, TEMPLATE_DISMISS_SELECTOR);
    wait_until(&mut visual, |_| {
        stored_database()
            .count_dismissed_templates()
            .expect("dismissals are counted")
            == 1
    });

    assert_eq!(banner_text(&view, &visual), None);
    assert_eq!(instruct_default(), None);
    let asked = props_requests(&runtime, &server);
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
    drop(visual);
    drop(view);
    cx.update(|_| ());
    let (view, mut visual) = relaunch(cx);
    wait_for_template_match(&view, &mut visual, &runtime, &server, asked + 2);
    assert_eq!(banner_text(&view, &visual), None);
}

#[gpui::test]
async fn nothing_is_offered_when_the_match_is_already_the_instruct_default(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let config = Config {
        instruct_preset: Some(chatml().to_string()),
        ..matching(ServerTemplateMatch::Ask)
    };
    let (view, mut visual, server) = open_chat_against(cx, &runtime, CHATML_TEMPLATE, config);

    wait_for_template_match(&view, &mut visual, &runtime, &server, 2);

    assert_eq!(banner_text(&view, &visual), None);
}

#[gpui::test]
async fn under_always_a_confident_match_is_switched_to_and_announced(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Always),
    );

    wait_until(&mut visual, |_| !shown.borrow().is_empty());

    assert_eq!(instruct_default(), Some(chatml().to_string()));
    assert_toast_text(
        &shown,
        "Switched instruct preset to ChatML to match the loaded model.",
    );
    assert_eq!(banner_text(&view, &visual), None);
}

#[gpui::test]
async fn under_never_the_server_is_not_asked_for_its_template(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Never),
    );

    // The model is reported before the context size, so by then any template match has
    // started, and it asks for the props before it ends.
    wait_until(&mut visual, |visual| {
        backend(&view, visual).context_size.is_some() && !template_match_busy(&view, visual)
    });

    assert_eq!(
        props_requests(&runtime, &server),
        1,
        "only the context size"
    );
    assert_eq!(banner_text(&view, &visual), None);
}

#[gpui::test]
async fn with_no_session_open_the_banner_waits_for_the_next_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let server = template_server(&runtime, CHATML_TEMPLATE);
    mount_replies(&runtime, &server, &["Hi"]);
    let (view, mut visual) = open_chatting_configured(
        cx,
        matching(ServerTemplateMatch::Ask),
        &mock_backend_url(&server),
        plaintext_startup(),
    );
    wait_for_template_match(&view, &mut visual, &runtime, &server, 2);
    assert_eq!(open_id(&view, &visual), None);
    assert!(rendered(&mut visual, TEMPLATE_SWITCH_SELECTOR).is_none());

    new_blank_chat(&view, &mut visual);
    send_message(&view, &mut visual, "Hello");
    wait_until(&mut visual, |visual| open_id(&view, visual).is_some());

    assert!(rendered(&mut visual, TEMPLATE_SWITCH_SELECTOR).is_some());
}

#[gpui::test]
async fn the_match_behaviour_select_saves_the_choice(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);

    click_in_settings(&mut visual, SERVER_TEMPLATE_MATCH_SELECTOR);
    click(
        &mut visual,
        server_template_match_option_selector(ServerTemplateMatch::Always),
    );

    assert_eq!(
        saved_config().server_template_match,
        ServerTemplateMatch::Always
    );
}

#[gpui::test]
async fn forget_clears_the_dismissed_templates_and_the_count_follows(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    db.record_template_dismissal("first").expect("dismissed");
    db.record_template_dismissal("second").expect("dismissed");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));
    open_settings_at(&mut visual, Section::Generation);
    let row = leak(settings_row_selector(Row::DismissedTemplates));
    let title = |count: u64| {
        leak(format!(
            "settings-title-Dismissed template suggestions ({count})"
        ))
    };
    wait_until(&mut visual, |visual| rendered(visual, title(2)).is_some());
    assert!(rendered(&mut visual, row).is_some());

    click_in_settings(&mut visual, FORGET_DISMISSED_TEMPLATES_SELECTOR);
    wait_until(&mut visual, |visual| rendered(visual, title(0)).is_some());

    assert_eq!(
        stored_database()
            .count_dismissed_templates()
            .expect("dismissals are counted"),
        0
    );
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
}

#[gpui::test]
async fn forget_brings_back_the_suggestion_dismissed_for_the_loaded_model(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );
    let offered = wait_for_banner(&view, &mut visual);
    click(&mut visual, TEMPLATE_DISMISS_SELECTOR);
    wait_until(&mut visual, |visual| banner_text(&view, visual).is_none());

    open_settings_at(&mut visual, Section::Generation);
    click_in_settings(&mut visual, FORGET_DISMISSED_TEMPLATES_SELECTOR);

    assert_eq!(wait_for_banner(&view, &mut visual), offered);
}

#[gpui::test]
async fn under_always_forget_leaves_an_instruct_preset_chosen_after_the_switch(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Always),
    );
    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    let llama = builtin_instruct("Llama 3 Instruct");
    stored_database()
        .record_template_dismissal("another model's template")
        .expect("dismissed");
    open_settings_at(&mut visual, Section::Generation);
    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(llama),
    );
    wait_until(&mut visual, |_| {
        instruct_default() == Some(llama.to_string())
    });
    let toasts = shown.borrow().len();
    let dismissed = leak("settings-title-Dismissed template suggestions (1)".to_owned());
    wait_until(&mut visual, |visual| rendered(visual, dismissed).is_some());

    click_in_settings(&mut visual, FORGET_DISMISSED_TEMPLATES_SELECTOR);
    let forgotten = leak("settings-title-Dismissed template suggestions (0)".to_owned());
    wait_until(&mut visual, |visual| {
        rendered(visual, forgotten).is_some() && !template_match_busy(&view, visual)
    });

    assert_eq!(instruct_default(), Some(llama.to_string()));
    assert_eq!(shown.borrow().len(), toasts);
    assert_eq!(banner_text(&view, &visual), None);
}

fn choose_match_mode(visual: &mut VisualTestContext, mode: ServerTemplateMatch) {
    open_settings_at(visual, Section::Generation);
    click_in_settings(visual, SERVER_TEMPLATE_MATCH_SELECTOR);
    click(visual, server_template_match_option_selector(mode));
    keys(visual, "escape");
}

#[gpui::test]
async fn moving_off_the_matching_preset_raises_the_banner(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let config = Config {
        instruct_preset: Some(chatml().to_string()),
        ..matching(ServerTemplateMatch::Ask)
    };
    let (view, mut visual, server) = open_chat_against(cx, &runtime, CHATML_TEMPLATE, config);
    wait_for_template_match(&view, &mut visual, &runtime, &server, 2);
    assert_eq!(banner_text(&view, &visual), None);
    open_settings_at(&mut visual, Section::Generation);

    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(builtin_instruct("Llama 3 Instruct")),
    );

    assert_eq!(
        wait_for_banner(&view, &mut visual),
        "The loaded model's chat template matches ChatML; you are using Llama 3 Instruct."
    );
    assert_eq!(props_requests(&runtime, &server), 2, "no new probe");
}

#[gpui::test]
async fn choosing_never_takes_the_banner_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );
    wait_for_banner(&view, &mut visual);

    choose_match_mode(&mut visual, ServerTemplateMatch::Never);

    wait_until(&mut visual, |visual| {
        banner_text(&view, visual).is_none() && !template_match_busy(&view, visual)
    });
}

#[gpui::test]
async fn leaving_never_asks_the_server_for_its_template(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Never),
    );
    wait_until(&mut visual, |visual| {
        backend(&view, visual).context_size.is_some() && !template_match_busy(&view, visual)
    });
    assert_eq!(
        props_requests(&runtime, &server),
        1,
        "only the context size"
    );

    choose_match_mode(&mut visual, ServerTemplateMatch::Ask);

    assert_eq!(
        wait_for_banner(&view, &mut visual),
        "The loaded model's chat template matches ChatML; you are using Mistral V3-Tekken."
    );
    assert_eq!(props_requests(&runtime, &server), 2);
}

#[gpui::test]
async fn choosing_always_switches_to_the_match_on_screen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );
    wait_for_banner(&view, &mut visual);

    choose_match_mode(&mut visual, ServerTemplateMatch::Always);

    wait_until(&mut visual, |_| instruct_default().is_some());
    assert_eq!(instruct_default(), Some(chatml().to_string()));
    wait_until(&mut visual, |visual| banner_text(&view, visual).is_none());
}

/// Where the question's card is drawn, checked to lie on top of whatever it reaches over: nothing
/// that is painted after it touches it, except what is in it.
fn question_on_top(visual: &mut VisualTestContext) -> Bounds<Pixels> {
    let question = bounds_of(visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR);
    visual.update(|window, cx| {
        let theme = cx.theme();
        let fill = Background::from(theme.background.blend(theme.foreground.alpha(0.08)));
        let scale = window.scale_factor();
        let area = question.scale(scale);
        let quads = window.painted_quads();
        let card = quads
            .iter()
            .position(|quad| quad.background == fill && area.union(&quad.bounds) == area)
            .expect("the question has an opaque card");
        // They are listed as they are painted: those that overlap can share one `order`.
        let (card, after) = (quads[card].bounds, &quads[card + 1..]);
        for quad in after {
            let seen = quad.bounds.intersect(&quad.content_mask.bounds);
            assert!(
                !seen.intersects(&card) || card.union(&seen) == card,
                "{seen:?} is painted over {card:?}"
            );
        }
    });
    question
}

/// The question floats over what is left of the message list. In a low window with a banner and
/// files under it there is no room for all of it there, and it covers the banner instead of the
/// title bar.
#[gpui::test]
async fn who_speaks_next_is_never_under_another_card_and_a_note_moves_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let server = template_server(&runtime, CHATML_TEMPLATE);
    // Files are only attached once their tokens are counted.
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "tokens": [1] })))
            .mount(&server),
    );
    let directed = GroupSetup {
        mode: ChatMode::Directed,
        ..GroupSetup::default()
    };
    let (view, mut visual, _) = open_group_with(
        cx,
        matching(ServerTemplateMatch::Ask),
        &mock_backend_url(&server),
        directed,
        &[],
        None,
    );
    wait_for_banner(&view, &mut visual);
    send_message(&view, &mut visual, "Hello both");
    let (_files, paths) = files_on_disk(&[("notes.md", "x"), ("one.bin", ""), ("two.bin", "")]);
    for path in &paths[1..] {
        std::fs::write(path, [0xff, 0xfe, 0x00]).expect("binary file is written");
    }

    for with_files in [false, true] {
        if with_files {
            attach(&mut visual, &paths);
            wait_until(&mut visual, |visual| {
                thumbnails(&view, visual).len() == 1
                    && chat_value(&view, visual, |chat, _| chat.attach_refusals()).len() == 2
            });
            settle_stored_work(&mut visual);
        }
        for window in [WIDE, NARROWEST] {
            // Drawn as often as the app does by itself, as a user who changes nothing more sees it.
            visual.simulate_resize(size(px(window.0), px(window.1)));
            visual.run_until_parked();
            let places = [
                MESSAGE_LIST_SELECTOR,
                WHO_SPEAKS_NEXT_STATUS_SELECTOR,
                COMPOSER_CARD_SELECTOR,
            ]
            .map(|selector| bounds_of(&mut visual, selector));
            let [list, _, card] = places;
            let question = question_on_top(&mut visual);
            assert!(question.top() >= list.top(), "{question:?} {list:?}");
            for name in [0, 1] {
                let name = bounds_of(&mut visual, leak(speaker_choice_selector(name)));
                assert!(
                    name.top() >= question.top() && name.bottom() <= question.bottom(),
                    "{window:?} {name:?} {question:?}"
                );
            }
            // What showed of the banner around the question would read as part of it.
            let docked = rendered(&mut visual, DOCKED_BANNER_SELECTOR);
            if window == WIDE {
                let docked = docked.expect("there is room for the banner");
                assert!(question.bottom() <= docked.top(), "{question:?} {docked:?}");
            } else {
                assert_eq!(docked, None);
                assert!(question.bottom() <= card.top(), "{question:?} {card:?}");
                assert!(list.bottom() < question.bottom(), "{question:?} {list:?}");
            }

            press_enter(&mut visual);
            draw_again(&mut visual);

            let note = bounds_of(&mut visual, COMMAND_NOTE_SELECTOR);
            assert!(
                note.top() >= list.top() && note.bottom() <= question.top(),
                "{window:?} {note:?} {question:?} {list:?}"
            );
            assert_eq!(question_on_top(&mut visual), question, "{window:?}");
            let with_note = [
                MESSAGE_LIST_SELECTOR,
                WHO_SPEAKS_NEXT_STATUS_SELECTOR,
                COMPOSER_CARD_SELECTOR,
            ]
            .map(|selector| bounds_of(&mut visual, selector));
            assert_eq!(with_note, places, "{window:?}");
            // Typing a space drops the note and keeps the question.
            type_message(&mut visual, " ");
            assert_eq!(rendered(&mut visual, COMMAND_NOTE_SELECTOR), None);
        }
    }

    click(&mut visual, leak(speaker_choice_selector(1)));
    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.who_speaks_next()),
        None
    );
}

/// A line over the composer goes down over the docked banner no further than the list is too low
/// for the line itself: room for a note is not its concern, and a note moves it nowhere.
#[gpui::test]
async fn a_line_reaches_over_the_banner_no_further_than_it_must(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );
    wait_for_banner(&view, &mut visual);
    type_message(&mut visual, &"line\n".repeat(6));
    for height in [MIN_WINDOW_HEIGHT, MIN_WINDOW_HEIGHT + 40.] {
        visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(height)));
        visual.run_until_parked();

        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        let line = bounds_of(&mut visual, UNANSWERED_SELECTOR);

        assert!(list.size.height < line.size.height + px(42.), "{list:?}");
        assert!(line.top() >= list.top(), "{line:?} {list:?}");
        assert!(
            line.top() == list.top() || line.bottom() <= list.bottom(),
            "{height}: {line:?} {list:?}"
        );
    }
}
