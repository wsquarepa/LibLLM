#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use crate::common;
use adamantine_app::data_dir_validation::DataDirContents;

use std::process::Command;

use adamantine_cli::validation;
use adamantine_core::config::Config;

fn setup_data_dir() -> tempfile::TempDir {
    let dir = common::temp_dir();
    adamantine_config::set_data_dir(dir.path().to_path_buf()).ok();
    adamantine_config::ensure_dirs().unwrap();
    dir
}

// ---------------------------------------------------------------------------
// Config tests
// ---------------------------------------------------------------------------

#[test]
fn message_commands_reject_malformed_config_without_overwriting() {
    for args in [
        &["-m", "hi"][..],
        &["--continue", "missing-session", "-m", "hi"][..],
    ] {
        let dir = common::temp_dir();
        let path = dir.path().join("config.toml");
        let contents = b"api_url = \"http://127.0.0.1:1/v1\"\ntls_skip_verify = nope\n";
        std::fs::write(&path, contents).unwrap();
        std::fs::write(dir.path().join("data.db"), []).unwrap();

        let output = Command::new(common::client_bin())
            .arg("-d")
            .arg(dir.path())
            .args(["--no-encrypt", "--api-url", "http://127.0.0.1:1/v1"])
            .args(args)
            .env_remove("ADAMANTINE_PASSKEY")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert_eq!(std::fs::read(&path).unwrap(), contents);
        assert_eq!(
            output.status.code(),
            Some(1),
            "args: {args:?}, stderr: {stderr}"
        );
        assert!(
            stderr.contains(&format!(
                "Error: failed to parse {} at line 2, column 19:",
                path.display()
            )),
            "args: {args:?}, stderr: {stderr}"
        );
    }
}

#[test]
fn config_save_load_roundtrip() {
    let dir = setup_data_dir();
    let root = dir.path();
    let _key = common::test_key(root);

    let cfg = Config {
        api_url: Some("http://roundtrip.test/v1".to_owned()),
        template_preset: Some("chatml".to_owned()),
        instruct_preset: Some("alpaca".to_owned()),
        reasoning_preset: Some("deepseek".to_owned()),
        worldbooks: vec!["lore.worldbook".to_owned()],
        tls_skip_verify: true,
        default_persona: Some("tester".to_owned()),
        sampling: adamantine_core::sampling::SamplingOverrides {
            temperature: Some(0.7),
            top_k: Some(40),
            ..Default::default()
        },
        ..Config::default()
    };

    adamantine_config::save(&cfg).unwrap();
    let loaded = adamantine_config::load().unwrap();

    assert_eq!(loaded.api_url.as_deref(), Some("http://roundtrip.test/v1"));
    assert_eq!(loaded.api_url(), "http://roundtrip.test/v1");
    assert_eq!(loaded.template_preset.as_deref(), Some("chatml"));
    assert_eq!(loaded.instruct_preset.as_deref(), Some("alpaca"));
    assert_eq!(loaded.reasoning_preset.as_deref(), Some("deepseek"));
    assert_eq!(loaded.worldbooks, vec!["lore.worldbook"]);
    assert!(loaded.tls_skip_verify);
    assert_eq!(loaded.default_persona.as_deref(), Some("tester"));
    assert_eq!(loaded.sampling.temperature, Some(0.7));
    assert_eq!(loaded.sampling.top_k, Some(40));
}

#[test]
fn config_missing_file_returns_default() {
    let dir = setup_data_dir();
    let _root = dir.path();

    assert!(!adamantine_config::config_path().exists());

    let cfg = adamantine_config::load().unwrap();
    assert!(
        cfg.api_url.is_none(),
        "missing config file should yield default (None) api_url, got {:?}",
        cfg.api_url
    );
}

#[test]
fn config_partial_toml() {
    let dir = setup_data_dir();
    let root = dir.path();
    let _key = common::test_key(root);

    let partial = "api_url = \"http://partial.test/v1\"\n";
    std::fs::write(adamantine_config::config_path(), partial).unwrap();

    let loaded = adamantine_config::load().unwrap();
    assert_eq!(loaded.api_url.as_deref(), Some("http://partial.test/v1"));
    assert!(loaded.sampling.temperature.is_none());
    assert!(loaded.worldbooks.is_empty());
    assert!(!loaded.tls_skip_verify);
    assert!(loaded.default_persona.is_none());
}

// ---------------------------------------------------------------------------
// Summarization config tests
// ---------------------------------------------------------------------------

#[test]
fn summarization_config_defaults() {
    let config: adamantine_core::config::Config = toml::from_str("").unwrap();
    assert!(config.summarization.enabled);
    assert_eq!(
        config.summarization.context_size,
        adamantine_core::config::MAX_SUMMARIZATION_CONTEXT_SIZE
    );
    assert_eq!(config.summarization.trigger_percent, 90);
    assert_eq!(config.summarization.keep_last, 4);
    assert!(config.summarization.api_url.is_none());
    assert!(!config.summarization.prompt.is_empty());
}

#[test]
fn summarization_config_custom() {
    let toml_str = r#"
[summarization]
enabled = false
api_url = "http://other:8080/v1"
context_size = 16384
trigger_percent = 10
keep_last = 6
prompt = "Custom prompt"
"#;
    let config: adamantine_core::config::Config = toml::from_str(toml_str).unwrap();
    assert!(!config.summarization.enabled);
    assert_eq!(
        config.summarization.api_url.as_deref(),
        Some("http://other:8080/v1")
    );
    assert_eq!(config.summarization.context_size, 16384);
    assert_eq!(config.summarization.trigger_percent, 10);
    assert_eq!(config.summarization.keep_last, 6);
    assert_eq!(config.summarization.prompt, "Custom prompt");
}

#[test]
fn summarization_trigger_percent_clamps_on_out_of_range() {
    let toml_str = r#"
[summarization]
trigger_percent = 250
"#;
    let config: adamantine_core::config::Config = toml::from_str(toml_str).unwrap();
    assert_eq!(config.summarization.trigger_percent, 250);
    assert_eq!(config.summarization.effective_trigger_percent(), 100);
}

#[test]
fn summarization_trigger_percent_clamps_zero() {
    let toml_str = r#"
[summarization]
trigger_percent = 0
"#;
    let config: adamantine_core::config::Config = toml::from_str(toml_str).unwrap();
    assert_eq!(config.summarization.trigger_percent, 0);
    assert_eq!(config.summarization.effective_trigger_percent(), 1);
}

// ---------------------------------------------------------------------------
// Migration tests
// ---------------------------------------------------------------------------

#[test]
fn config_survives_migration() {
    let dir = setup_data_dir();
    let root = dir.path();
    let _key = common::test_key(root);

    let cfg = Config {
        api_url: Some("http://survive.test/v1".to_owned()),
        ..Config::default()
    };
    adamantine_config::save(&cfg).unwrap();

    adamantine_config::migrate_config();

    let loaded = adamantine_config::load().unwrap();
    assert_eq!(loaded.api_url.as_deref(), Some("http://survive.test/v1"));
}

// ---------------------------------------------------------------------------
// Data directory validation tests
// ---------------------------------------------------------------------------

#[test]
fn validate_data_dir_creates_missing_dir() {
    let parent = common::temp_dir();
    let new_path = parent.path().join("brand_new");
    assert!(!new_path.exists());

    let contents = validation::validate_data_dir(&new_path, false).unwrap();
    assert_eq!(contents, DataDirContents::Fresh);
    assert!(new_path.is_dir());
}

#[test]
fn validate_data_dir_accepts_empty_dir() {
    let dir = common::temp_dir();
    let contents = validation::validate_data_dir(dir.path(), false).unwrap();
    assert_eq!(contents, DataDirContents::Fresh);
}

#[test]
fn validate_data_dir_rejects_non_adamantine_dir() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join("random.txt"), "not admc").unwrap();

    let err = validation::validate_data_dir(dir.path(), false).unwrap_err();
    assert!(
        format!("{err}").contains("does not appear to be an Adamantine Chat data directory"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_data_dir_accepts_encrypted_dir_with_salt_and_data_db() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join(".salt"), [0u8; 16]).unwrap();
    std::fs::write(dir.path().join("data.db"), "").unwrap();

    let contents = validation::validate_data_dir(dir.path(), false).unwrap();
    assert_eq!(contents, DataDirContents::Existing);
}

#[test]
fn validate_data_dir_rejects_config_only_in_encrypted_mode() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join("config.toml"), "").unwrap();

    let err = validation::validate_data_dir(dir.path(), false).unwrap_err();
    assert!(
        format!("{err}").contains("does not appear to be an Adamantine Chat data directory"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_data_dir_rejects_salt_without_data_db_in_encrypted_mode() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join(".salt"), [0u8; 16]).unwrap();

    let err = validation::validate_data_dir(dir.path(), false).unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains(".salt") && msg.contains("data.db"),
        "expected error to mention .salt/data.db mismatch, got: {msg}"
    );
}

#[test]
fn validate_data_dir_rejects_data_db_without_salt_in_encrypted_mode() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join("data.db"), "").unwrap();

    let err = validation::validate_data_dir(dir.path(), false).unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("data.db") && msg.contains(".salt") && msg.contains("--no-encrypt"),
        "expected error to mention data.db/.salt mismatch and suggest --no-encrypt, got: {msg}"
    );
}

#[test]
fn validate_data_dir_accepts_plaintext_dir_with_no_encrypt() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join("config.toml"), "").unwrap();
    std::fs::write(dir.path().join("data.db"), "").unwrap();

    let contents = validation::validate_data_dir(dir.path(), true).unwrap();
    assert_eq!(contents, DataDirContents::Existing);
}

#[test]
fn validate_data_dir_accepts_data_db_only_with_no_encrypt() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join("data.db"), "").unwrap();

    let contents = validation::validate_data_dir(dir.path(), true).unwrap();
    assert_eq!(contents, DataDirContents::Existing);
}

#[test]
fn validate_data_dir_accepts_legacy_sessions_directory() {
    let dir = common::temp_dir();
    let sessions_dir = dir.path().join("sessions");
    std::fs::create_dir(&sessions_dir).unwrap();
    std::fs::write(sessions_dir.join("session.json"), "{}").unwrap();

    let contents = validation::validate_data_dir(dir.path(), false).unwrap();
    assert_eq!(contents, DataDirContents::Existing);
}

#[test]
fn validate_data_dir_rejects_file_path() {
    let dir = common::temp_dir();
    let file_path = dir.path().join("not_a_dir");
    std::fs::write(&file_path, "").unwrap();

    let err = validation::validate_data_dir(&file_path, false).unwrap_err();
    assert!(
        format!("{err}").contains("is not a directory"),
        "unexpected error: {err}"
    );
}

#[test]
fn is_adamantine_data_dir_encrypted_requires_salt_and_data_db() {
    let dir = common::temp_dir();
    assert!(!validation::is_adamantine_data_dir(dir.path(), false));

    std::fs::write(dir.path().join(".salt"), [0u8; 16]).unwrap();
    assert!(!validation::is_adamantine_data_dir(dir.path(), false));

    std::fs::write(dir.path().join("data.db"), "").unwrap();
    assert!(validation::is_adamantine_data_dir(dir.path(), false));
}

#[test]
fn is_adamantine_data_dir_plaintext_requires_data_db() {
    let dir = common::temp_dir();
    assert!(!validation::is_adamantine_data_dir(dir.path(), true));

    std::fs::write(dir.path().join("config.toml"), "").unwrap();
    assert!(!validation::is_adamantine_data_dir(dir.path(), true));

    std::fs::write(dir.path().join("data.db"), "").unwrap();
    assert!(validation::is_adamantine_data_dir(dir.path(), true));
}

#[test]
fn is_adamantine_data_dir_detects_legacy_data() {
    let dir = common::temp_dir();
    let sessions_dir = dir.path().join("sessions");
    std::fs::create_dir(&sessions_dir).unwrap();
    std::fs::write(sessions_dir.join("session.json"), "{}").unwrap();
    assert!(validation::is_adamantine_data_dir(dir.path(), false));
    assert!(validation::is_adamantine_data_dir(dir.path(), true));
}

#[test]
fn log_filter_without_debug_is_a_parse_error() {
    use clap::Parser;
    let result = adamantine_cli::cli::Args::try_parse_from(["admc", "--log-filter", "info"]);
    assert!(
        result.is_err(),
        "expected parse failure but parsing succeeded"
    );
    let err = result.err().unwrap().to_string();
    assert!(
        err.contains("--debug") || err.contains("debug"),
        "unexpected error message: {err}"
    );
}

#[test]
fn log_filter_with_debug_parses() {
    use clap::Parser;
    let result = adamantine_cli::cli::Args::try_parse_from([
        "admc",
        "--debug",
        "/tmp/x.log",
        "--log-filter",
        "info",
    ]);
    assert!(result.is_ok(), "expected parse success but got an error");
}

#[test]
fn validate_data_dir_treats_regular_lock_and_pid_files_as_empty() {
    let dir = common::temp_dir();
    std::fs::write(dir.path().join(".lock.pid"), "1234\n").unwrap();
    assert_eq!(
        validation::validate_data_dir(dir.path(), true).unwrap(),
        DataDirContents::Fresh
    );
    assert_eq!(
        validation::validate_data_dir(dir.path(), false).unwrap(),
        DataDirContents::Fresh
    );
    std::fs::write(dir.path().join(".lock"), "").unwrap();
    assert_eq!(
        validation::validate_data_dir(dir.path(), true).unwrap(),
        DataDirContents::Fresh
    );
    assert_eq!(
        validation::validate_data_dir(dir.path(), false).unwrap(),
        DataDirContents::Fresh
    );

    std::fs::write(dir.path().join("unrelated.txt"), "unrelated data").unwrap();
    assert!(validation::validate_data_dir(dir.path(), true).is_err());
    assert!(validation::validate_data_dir(dir.path(), false).is_err());
}

#[test]
fn validate_data_dir_rejects_directories_named_lock_or_pid() {
    for name in [".lock", ".lock.pid"] {
        let dir = common::temp_dir();
        std::fs::create_dir(dir.path().join(name)).unwrap();
        assert!(validation::validate_data_dir(dir.path(), true).is_err());
        assert!(validation::validate_data_dir(dir.path(), false).is_err());
    }
}
