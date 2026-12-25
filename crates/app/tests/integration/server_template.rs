//! The Server template match, through the app crate's public API: the template-match probe
//! against a wiremock props endpoint, and the decision it leads to on a real database.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use adamantine_app::server_template::{self, MatchSchedule, Suggestion, TemplateDecision};
use adamantine_core::config::{Auth, Config, ServerTemplateMatch};
use adamantine_core::preset::{DEFAULT_INSTRUCT_PRESET_ID, builtin_instruct_presets, find_by_name};
use adamantine_protocol::client::ApiClient;
use adamantine_storage::db::Database;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CHATML_TEMPLATE: &str = "{% for message in messages %}<|im_start|>{{ message['role'] }}\n\
    {{ message['content'] }}<|im_end|>\n{% endfor %}\
    {% if add_generation_prompt %}<|im_start|>assistant\n{% endif %}";
/// ChatML with a longer assistant header: closest to ChatML without matching it.
const NEAR_CHATML_TEMPLATE: &str = "{% for message in messages %}<|im_start|>{{ message['role'] }}\n\
    {{ message['content'] }}<|im_end|>\n{% endfor %}\
    {% if add_generation_prompt %}<|im_start|>the_assistant\n{% endif %}";
const UNLIKE_ANY_TEMPLATE: &str = "{% for message in messages %}@@{{ message['content'] }}@@\
    {% endfor %}";

fn chatml_id() -> Uuid {
    find_by_name(&builtin_instruct_presets(), "ChatML")
        .unwrap()
        .id
}

struct DataDir {
    _dir: TempDir,
    db: Database,
}

impl DataDir {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        Self { _dir: dir, db }
    }
}

fn config(mode: ServerTemplateMatch, instruct: Uuid) -> Config {
    Config {
        instruct_preset: Some(instruct.to_string()),
        server_template_match: mode,
        ..Config::default()
    }
}

async fn server_reporting(props: serde_json::Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/props"))
        .respond_with(ResponseTemplate::new(200).set_body_json(props))
        .mount(&server)
        .await;
    server
}

fn client(server: &MockServer) -> ApiClient {
    ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None)
}

/// What the probe and the decision make of `template` under `config`.
async fn decision_for(data: &DataDir, config: &Config, template: &str) -> TemplateDecision {
    let server = server_reporting(json!({ "chat_template": template })).await;
    let fetched = server_template::probe(&client(&server), config.server_template_match)
        .await
        .unwrap();
    server_template::decide(&data.db, config, &fetched).unwrap()
}

#[tokio::test]
async fn under_ask_a_confident_match_is_offered_naming_both_presets() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Ask, DEFAULT_INSTRUCT_PRESET_ID);

    let decision = decision_for(&data, &config, CHATML_TEMPLATE).await;

    let TemplateDecision::Ask(suggestion) = decision else {
        panic!("{decision:?}");
    };
    assert_eq!(
        suggestion.suggestion,
        Suggestion::Confident {
            preset: chatml_id(),
            name: "ChatML".to_owned(),
        }
    );
    assert_eq!(suggestion.current, "Mistral V3-Tekken");
}

#[tokio::test]
async fn under_ask_a_near_match_is_offered_with_its_similarity() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Ask, DEFAULT_INSTRUCT_PRESET_ID);

    let decision = decision_for(&data, &config, NEAR_CHATML_TEMPLATE).await;

    let TemplateDecision::Ask(suggestion) = decision else {
        panic!("{decision:?}");
    };
    let Suggestion::BestGuess {
        preset,
        name,
        percent,
    } = suggestion.suggestion
    else {
        panic!("{:?}", suggestion.suggestion);
    };
    assert_eq!((preset, name.as_str()), (chatml_id(), "ChatML"));
    assert!((85..98).contains(&percent), "{percent}");
}

#[tokio::test]
async fn under_ask_a_template_like_no_preset_is_reported() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Ask, DEFAULT_INSTRUCT_PRESET_ID);

    let decision = decision_for(&data, &config, UNLIKE_ANY_TEMPLATE).await;

    let TemplateDecision::Ask(suggestion) = decision else {
        panic!("{decision:?}");
    };
    assert_eq!(suggestion.suggestion, Suggestion::NoMatch);
}

#[tokio::test]
async fn nothing_is_said_when_the_match_is_already_in_use() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Ask, chatml_id());

    let decision = decision_for(&data, &config, CHATML_TEMPLATE).await;

    assert_eq!(decision, TemplateDecision::Quiet);
}

#[tokio::test]
async fn under_always_a_confident_match_is_switched_to() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Always, DEFAULT_INSTRUCT_PRESET_ID);

    let decision = decision_for(&data, &config, CHATML_TEMPLATE).await;

    assert_eq!(
        decision,
        TemplateDecision::Switch {
            preset: chatml_id(),
            name: "ChatML".to_owned(),
        }
    );
}

#[tokio::test]
async fn under_always_a_near_match_or_no_match_still_asks() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Always, DEFAULT_INSTRUCT_PRESET_ID);

    for template in [NEAR_CHATML_TEMPLATE, UNLIKE_ANY_TEMPLATE] {
        let decision = decision_for(&data, &config, template).await;
        assert!(matches!(decision, TemplateDecision::Ask(_)), "{decision:?}");
    }
}

#[tokio::test]
async fn under_never_the_server_is_not_asked_for_its_template() {
    let server = server_reporting(json!({ "chat_template": CHATML_TEMPLATE })).await;

    let fetched = server_template::probe(&client(&server), ServerTemplateMatch::Never).await;

    assert_eq!(fetched, None);
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_template_already_fetched_is_left_alone_once_the_setting_is_never() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Never, DEFAULT_INSTRUCT_PRESET_ID);

    let decision = server_template::decide(&data.db, &config, CHATML_TEMPLATE).unwrap();

    assert_eq!(decision, TemplateDecision::Quiet);
}

#[tokio::test]
async fn a_server_without_a_template_or_props_endpoint_reports_nothing() {
    let empty = server_reporting(json!({ "chat_template": "" })).await;
    let missing =
        server_reporting(json!({ "default_generation_settings": { "n_ctx": 4096 } })).await;
    let no_endpoint = MockServer::start().await;

    for server in [empty, missing, no_endpoint] {
        let fetched = server_template::probe(&client(&server), ServerTemplateMatch::Ask).await;
        assert_eq!(fetched, None);
    }
}

#[tokio::test]
async fn a_dismissed_template_is_not_offered_again_until_dismissals_are_forgotten() {
    let data = DataDir::new();
    let config = config(ServerTemplateMatch::Ask, DEFAULT_INSTRUCT_PRESET_ID);
    let TemplateDecision::Ask(suggestion) = decision_for(&data, &config, CHATML_TEMPLATE).await
    else {
        panic!("the match is offered");
    };

    server_template::dismiss(&data.db, &suggestion).unwrap();

    assert_eq!(server_template::dismissed_count(&data.db).unwrap(), 1);
    assert_eq!(
        decision_for(&data, &config, CHATML_TEMPLATE).await,
        TemplateDecision::Quiet
    );
    let always = Config {
        server_template_match: ServerTemplateMatch::Always,
        ..config.clone()
    };
    assert_eq!(
        decision_for(&data, &always, CHATML_TEMPLATE).await,
        TemplateDecision::Switch {
            preset: chatml_id(),
            name: "ChatML".to_owned(),
        },
        "a dismissal stops the banner, not a confident switch under Always"
    );
    assert!(matches!(
        decision_for(&data, &config, NEAR_CHATML_TEMPLATE).await,
        TemplateDecision::Ask(_)
    ));

    assert_eq!(server_template::forget_dismissals(&data.db).unwrap(), 1);

    assert_eq!(server_template::dismissed_count(&data.db).unwrap(), 0);
    assert_eq!(
        decision_for(&data, &config, CHATML_TEMPLATE).await,
        TemplateDecision::Ask(suggestion)
    );
}

#[test]
fn the_template_is_matched_again_only_when_the_model_changes_or_the_connection_is_saved() {
    let mut schedule = MatchSchedule::default();

    assert!(
        schedule.model_reported("tiny"),
        "the first report at startup"
    );
    assert!(!schedule.model_reported("tiny"), "the same model again");
    assert!(schedule.model_reported("large"), "a model swap");

    schedule.connection_changed();

    assert!(
        schedule.model_reported("large"),
        "after a connection is saved"
    );
    assert!(!schedule.model_reported("large"));
}
