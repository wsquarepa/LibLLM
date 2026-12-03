//! The Server template match: the docked banner about the loaded model's chat template, Switch,
//! Compare, Dismiss and Open instruct presets, the toast under Always, and the Settings ›
//! Generation rows that decide how the app acts and forget dismissals.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::presets::PresetKind;
use adamantine_core::config::{Config, ServerTemplateMatch};
use adamantine_core::preset::{DEFAULT_INSTRUCT_PRESET_ID, builtin_instruct_presets};
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    DOCKED_BANNER_SELECTOR, TEMPLATE_COMPARE_SELECTOR, TEMPLATE_DISMISS_SELECTOR,
    TEMPLATE_OPEN_PRESETS_SELECTOR, TEMPLATE_SWITCH_SELECTOR,
};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::library::{Kind, global_preset_row_selector};
use adamantine_gui::settings_modal::{
    FORGET_DISMISSED_TEMPLATES_SELECTOR, Row, SERVER_TEMPLATE_MATCH_SELECTOR, Section,
    preset_option_selector, preset_select_selector, server_template_match_option_selector,
    settings_row_selector,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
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

fn chatml() -> Uuid {
    builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id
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

fn instruct_default() -> Option<String> {
    saved_config().instruct_preset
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

    click(&mut visual, TEMPLATE_SWITCH_SELECTOR);

    assert_eq!(instruct_default(), Some(chatml().to_string()));
    assert_eq!(banner_text(&view, &visual), None);
    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_none());
}

#[gpui::test]
async fn choosing_the_match_in_settings_takes_its_banner_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("runtime starts");
    let (view, mut visual, _server) = open_chat_against(
        cx,
        &runtime,
        CHATML_TEMPLATE,
        matching(ServerTemplateMatch::Ask),
    );
    wait_for_banner(&view, &mut visual);
    open_settings_at(&mut visual, Section::Generation);

    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(chatml()),
    );

    wait_until(&mut visual, |visual| banner_text(&view, visual).is_none());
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
    assert!(rendered(&mut visual, TEMPLATE_SWITCH_SELECTOR).is_some());

    allow_library_reads(&visual);
    click(&mut visual, TEMPLATE_COMPARE_SELECTOR);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            view.library()
                .is_some_and(|library| library.read(cx).instruct_editor().is_some())
        })
    });

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Instruct presets / ChatML")
    );
    assert_eq!(instruct_default(), None, "Compare switches nothing");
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

    allow_library_reads(&visual);
    click(&mut visual, TEMPLATE_OPEN_PRESETS_SELECTOR);
    let default_row = leak(global_preset_row_selector(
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
    let (view, mut visual, _server) = open_chat_against(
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
    let (view, mut visual) = relaunch(cx);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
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

    wait_until(&mut visual, |_| props_requests(&runtime, &server) >= 2);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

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

    wait_until(&mut visual, |_| instruct_default().is_some());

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

    wait_until(&mut visual, |visual| {
        backend(&view, visual).context_size.is_some() && is_idle(&view, visual)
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
    wait_until(&mut visual, |_| props_requests(&runtime, &server) >= 2);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert_eq!(open_id(&view, &visual), None);
    assert!(rendered(&mut visual, TEMPLATE_SWITCH_SELECTOR).is_none());

    new_blank_chat(&mut visual);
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
