//! Seam 3: the GUI root view under GPUI's headless test context, against a mocked completions
//! server. Proves a tokio-based future from the application crate runs under the GUI's runtime
//! integration and that the view state reflects its result.

use adamantine_core::config::Auth;
use adamantine_gui::app_view::{AppView, BackendState, ModelStatus};
use adamantine_gui::startup::{APP_ID, WINDOW_TITLE, init, open_main_window, window_options};
use adamantine_protocol::client::ApiClient;
use gpui::TestAppContext;
use gpui_component::Root;
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MOCK_MODEL: &str = "mock-model";
const MOCK_CONTEXT_SIZE: usize = 4096;

/// Starts the mock on a runtime the test owns: wiremock needs a tokio reactor, which GPUI's test
/// executor does not provide. The runtime must outlive the test so the server keeps serving.
fn start_mock_backend(runtime: &Runtime) -> MockServer {
    runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": MOCK_MODEL }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "default_generation_settings": { "n_ctx": MOCK_CONTEXT_SIZE }
            })))
            .mount(&server)
            .await;
        server
    })
}

#[gpui::test]
async fn root_view_reflects_mocked_backend(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
    cx.executor().allow_parking();

    cx.update(|cx| init(cx).expect("GUI initialises"));
    let window = cx.update(open_main_window).expect("main window opens");
    let view = window
        .read_with(cx, |root: &Root, _| {
            root.view()
                .clone()
                .downcast::<AppView>()
                .expect("root hosts the app view")
        })
        .expect("window is open");
    assert_eq!(
        view.read_with(cx, |view, _| view.backend().clone()),
        BackendState::default()
    );

    let probe = view.update(cx, |view, cx| view.probe_backend(client, cx));
    probe.await;

    let backend = view.read_with(cx, |view, _| view.backend().clone());
    assert_eq!(backend.model, ModelStatus::Ready(MOCK_MODEL.to_owned()));
    assert_eq!(backend.context_size, Some(MOCK_CONTEXT_SIZE));
}

#[gpui::test]
async fn root_view_reports_unreachable_backend(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
    cx.executor().allow_parking();

    cx.update(|cx| init(cx).expect("GUI initialises"));
    let window = cx.update(open_main_window).expect("main window opens");
    let view = window
        .read_with(cx, |root: &Root, _| {
            root.view()
                .clone()
                .downcast::<AppView>()
                .expect("root hosts the app view")
        })
        .expect("window is open");

    view.update(cx, |view, cx| view.probe_backend(client, cx))
        .await;

    let backend = view.read_with(cx, |view, _| view.backend().clone());
    assert!(
        matches!(backend.model, ModelStatus::Failed(_)),
        "unexpected model status: {:?}",
        backend.model
    );
    assert_eq!(backend.context_size, None);
}

#[test]
fn window_declares_title_and_app_id() {
    let options = window_options();
    assert_eq!(options.app_id.as_deref(), Some(APP_ID));
    assert_eq!(APP_ID, "dev.wsquarepa.Adamantine");
    let title = options.titlebar.and_then(|titlebar| titlebar.title);
    assert_eq!(title.as_deref(), Some(WINDOW_TITLE));
    assert_eq!(WINDOW_TITLE, "Adamantine Chat");
}
