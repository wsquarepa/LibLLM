//! `admc preset`, and that `admc` itself never offers a server template match.

use std::process::{Command, Output};

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_storage::db::Database;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;

const CHATML_TEMPLATE: &str = "{% for message in messages %}<|im_start|>{{ message['role'] }}\n\
    {{ message['content'] }}<|im_end|>\n{% endfor %}\
    {% if add_generation_prompt %}<|im_start|>assistant\n{% endif %}";

fn admc(data_dir: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data_dir)
        .arg("--no-encrypt")
        .args(args)
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(std::process::Stdio::null());
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn assert_succeeded(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        text(&output.stdout),
        text(&output.stderr)
    );
}

#[test]
fn forget_dismissals_clears_every_dismissed_template_and_says_how_many() {
    let dir = common::temp_dir();
    let db = set_up_plaintext(dir.path()).unwrap().database;
    db.record_template_dismissal("first").unwrap();
    db.record_template_dismissal("second").unwrap();
    drop(db);

    let output = admc(dir.path(), &["preset", "forget-dismissals"])
        .output()
        .unwrap();

    assert_succeeded(&output);
    assert_eq!(
        text(&output.stdout),
        "Forgot 2 dismissed template suggestions.\n"
    );
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    assert_eq!(db.count_dismissed_templates().unwrap(), 0);

    let again = admc(dir.path(), &["preset", "forget-dismissals"])
        .output()
        .unwrap();

    assert_succeeded(&again);
    assert_eq!(
        text(&again.stdout),
        "Forgot 0 dismissed template suggestions.\n"
    );

    db.record_template_dismissal("third").unwrap();
    drop(db);
    let one = admc(dir.path(), &["preset", "forget-dismissals"])
        .output()
        .unwrap();

    assert_succeeded(&one);
    assert_eq!(
        text(&one.stdout),
        "Forgot 1 dismissed template suggestion.\n"
    );
}

#[tokio::test]
async fn a_message_never_suggests_an_instruct_preset_for_the_server_template() {
    let dir = common::temp_dir();
    drop(set_up_plaintext(dir.path()).unwrap());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/props"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "chat_template": CHATML_TEMPLATE,
            "default_generation_settings": { "n_ctx": 4096 },
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;
    let command = admc(dir.path(), &["--api-url", &server.uri(), "-m", "hello"]);

    let output = tokio::task::spawn_blocking(move || {
        let mut command = command;
        command.output()
    })
    .await
    .unwrap()
    .unwrap();

    assert_succeeded(&output);
    let printed = format!("{}{}", text(&output.stdout), text(&output.stderr));
    assert!(printed.contains("reply-marker"), "{printed}");
    for hint in ["ChatML", "template", "instruct preset"] {
        assert!(!printed.contains(hint), "{hint} in {printed}");
    }
}
