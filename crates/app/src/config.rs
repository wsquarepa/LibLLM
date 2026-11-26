//! Effective runtime settings and persistence of configuration edits.

use adamantine_core::preset::InstructPreset;
use adamantine_core::sampling::SamplingParams;
use adamantine_protocol::client::ApiClient;

pub fn non_empty(s: &str) -> Option<String> {
    if s.trim().is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

pub fn load_tabbed_config_sections(
    cfg: &adamantine_core::config::Config,
    overrides: &adamantine_core::config::CliOverrides,
) -> Vec<Vec<String>> {
    let defaults = adamantine_core::sampling::SamplingParams::default();

    let general = vec![
        overrides
            .api_url
            .as_deref()
            .or(cfg.api_url.as_deref())
            .unwrap_or(adamantine_core::config::Config::default().api_url())
            .to_owned(),
        cfg.auth.kind().to_string(),
        cfg.template_preset
            .as_deref()
            .unwrap_or("Default")
            .to_owned(),
        overrides
            .template
            .as_deref()
            .or(cfg.instruct_preset.as_deref())
            .unwrap_or("Mistral V3-Tekken")
            .to_owned(),
        cfg.reasoning_preset.as_deref().unwrap_or("OFF").to_owned(),
        if overrides.tls_skip_verify {
            "true".to_owned()
        } else {
            cfg.tls_skip_verify.to_string()
        },
    ];

    let sampling = vec![
        overrides
            .sampling
            .temperature
            .or(cfg.sampling.temperature)
            .unwrap_or(defaults.temperature)
            .to_string(),
        overrides
            .sampling
            .top_k
            .or(cfg.sampling.top_k)
            .unwrap_or(defaults.top_k)
            .to_string(),
        overrides
            .sampling
            .top_p
            .or(cfg.sampling.top_p)
            .unwrap_or(defaults.top_p)
            .to_string(),
        overrides
            .sampling
            .min_p
            .or(cfg.sampling.min_p)
            .unwrap_or(defaults.min_p)
            .to_string(),
        overrides
            .sampling
            .repeat_last_n
            .or(cfg.sampling.repeat_last_n)
            .unwrap_or(defaults.repeat_last_n)
            .to_string(),
        overrides
            .sampling
            .repeat_penalty
            .or(cfg.sampling.repeat_penalty)
            .unwrap_or(defaults.repeat_penalty)
            .to_string(),
        overrides
            .sampling
            .max_tokens
            .or(cfg.sampling.max_tokens)
            .unwrap_or(defaults.max_tokens)
            .to_string(),
    ];

    let backup = vec![
        cfg.backup.enabled.to_string(),
        cfg.backup.keep_all_days.to_string(),
        cfg.backup.keep_daily_days.to_string(),
        cfg.backup.keep_weekly_days.to_string(),
        cfg.backup.rebase_threshold_percent.to_string(),
        cfg.backup.rebase_hard_ceiling.to_string(),
    ];

    let summarization = vec![
        cfg.summarization.enabled.to_string(),
        cfg.summarization.api_url.clone().unwrap_or_default(),
        cfg.summarization.context_size.to_string(),
        cfg.summarization.trigger_percent.to_string(),
        cfg.summarization.keep_last.to_string(),
        cfg.summarization.prompt.clone(),
    ];

    let files = vec![
        cfg.files.enabled.to_string(),
        cfg.files.per_file_bytes.to_string(),
        cfg.files.per_message_bytes.to_string(),
        match cfg.files.summarize_mode {
            adamantine_core::config::FileSummarizeMode::Eager => "eager".to_owned(),
            adamantine_core::config::FileSummarizeMode::Lazy => "lazy".to_owned(),
        },
        cfg.files.summary_prompt.clone(),
    ];

    vec![general, sampling, backup, summarization, files, Vec::new()]
}

pub fn config_locked_fields_by_section(
    overrides: &adamantine_core::config::CliOverrides,
) -> Vec<Vec<usize>> {
    let mut general: Vec<usize> = Vec::new();
    let mut sampling: Vec<usize> = Vec::new();
    if overrides.api_url.is_some() {
        general.push(0);
    }
    let auth_overridden = overrides.auth_type.is_some()
        || overrides.auth_basic_username.is_some()
        || overrides.auth_basic_password.is_some()
        || overrides.auth_bearer_token.is_some()
        || overrides.auth_header_name.is_some()
        || overrides.auth_header_value.is_some()
        || overrides.auth_query_name.is_some()
        || overrides.auth_query_value.is_some();
    if auth_overridden {
        general.push(1);
    }
    if overrides.template.is_some() {
        general.push(3);
    }
    if overrides.tls_skip_verify {
        general.push(5);
    }
    if overrides.sampling.temperature.is_some() {
        sampling.push(0);
    }
    if overrides.sampling.top_k.is_some() {
        sampling.push(1);
    }
    if overrides.sampling.top_p.is_some() {
        sampling.push(2);
    }
    if overrides.sampling.min_p.is_some() {
        sampling.push(3);
    }
    if overrides.sampling.repeat_last_n.is_some() {
        sampling.push(4);
    }
    if overrides.sampling.repeat_penalty.is_some() {
        sampling.push(5);
    }
    if overrides.sampling.max_tokens.is_some() {
        sampling.push(6);
    }
    vec![
        general,
        sampling,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ]
}

pub fn apply_tabbed_config_fields(
    sections: &[Vec<String>],
    existing: adamantine_core::config::Config,
    overrides: &adamantine_core::config::CliOverrides,
) -> anyhow::Result<()> {
    let locked = config_locked_fields_by_section(overrides);
    let general = &sections[0];
    let sampling = &sections[1];
    let backup = &sections[2];
    let summarization = &sections[3];
    let files_section = &sections[4];

    let api_url = if locked[0].contains(&0) {
        existing.api_url.clone()
    } else {
        non_empty(&general[0])
    };
    // Authentication is persisted separately by the caller.
    let template_preset = non_empty(&general[2]);
    let instruct_preset = if locked[0].contains(&3) {
        existing.instruct_preset.clone()
    } else {
        non_empty(&general[3])
    };
    let reasoning_preset = non_empty(&general[4]).filter(|v| !v.eq_ignore_ascii_case("OFF"));
    let tls_skip_verify = if locked[0].contains(&5) {
        existing.tls_skip_verify
    } else {
        general[5] == "true"
    };

    let temperature = if locked[1].contains(&0) {
        existing.sampling.temperature
    } else {
        parse_f64_clamped(&sampling[0], 0.0, 2.0)
    };
    let top_k = if locked[1].contains(&1) {
        existing.sampling.top_k
    } else {
        parse_i64_clamped(&sampling[1], 1, 100)
    };
    let top_p = if locked[1].contains(&2) {
        existing.sampling.top_p
    } else {
        parse_f64_clamped(&sampling[2], 0.0, 1.0)
    };
    let min_p = if locked[1].contains(&3) {
        existing.sampling.min_p
    } else {
        parse_f64_clamped(&sampling[3], 0.0, 1.0)
    };
    let repeat_last_n = if locked[1].contains(&4) {
        existing.sampling.repeat_last_n
    } else {
        parse_i64_clamped(&sampling[4], -1, 32767)
    };
    let repeat_penalty = if locked[1].contains(&5) {
        existing.sampling.repeat_penalty
    } else {
        parse_f64_clamped(&sampling[5], 0.0, 2.0)
    };
    let max_tokens = if locked[1].contains(&6) {
        existing.sampling.max_tokens
    } else {
        parse_i64_clamped(&sampling[6], -1, 32767)
    };

    let backup_cfg = adamantine_core::config::BackupConfig {
        enabled: backup[0] == "true",
        keep_all_days: parse_u32_clamped(&backup[1], 0, 3650),
        keep_daily_days: parse_u32_clamped(&backup[2], 0, 3650),
        keep_weekly_days: parse_u32_clamped(&backup[3], 0, 3650),
        rebase_threshold_percent: parse_u32_clamped(&backup[4], 0, 100),
        rebase_hard_ceiling: parse_u32_clamped(&backup[5], 0, 100),
    };

    let summarization_api_url = if summarization[1].trim().is_empty() {
        None
    } else {
        Some(summarization[1].clone())
    };
    let summarization_cfg = adamantine_core::config::SummarizationConfig {
        enabled: summarization[0] == "true",
        api_url: summarization_api_url,
        context_size: parse_usize_clamped(
            &summarization[2],
            512,
            adamantine_core::config::MAX_SUMMARIZATION_CONTEXT_SIZE,
        ),
        trigger_percent: parse_u8_clamped(&summarization[3], 1, 100),
        keep_last: parse_usize_clamped(&summarization[4], 1, 100),
        prompt: summarization[5].clone(),
    };

    let cfg = adamantine_core::config::Config {
        api_url,
        template_preset,
        instruct_preset,
        reasoning_preset,
        sampling: adamantine_core::sampling::SamplingOverrides {
            temperature,
            top_k,
            top_p,
            min_p,
            repeat_last_n,
            repeat_penalty,
            max_tokens,
        },
        worldbooks: existing.worldbooks,
        tls_skip_verify,
        default_persona: existing.default_persona,
        macros: existing.macros,
        backup: backup_cfg,
        summarization: summarization_cfg,
        auth: existing.auth,
        regex: existing.regex,
        files: adamantine_core::config::FilesConfig {
            enabled: files_section[0] == "true",
            per_file_bytes: parse_usize_clamped(&files_section[1], 0, usize::MAX),
            per_message_bytes: parse_usize_clamped(&files_section[2], 0, usize::MAX),
            summarize_mode: match files_section.get(3).map(String::as_str) {
                Some("lazy") => adamantine_core::config::FileSummarizeMode::Lazy,
                _ => adamantine_core::config::FileSummarizeMode::Eager,
            },
            summary_prompt: match files_section.get(4) {
                Some(s) => s.clone(),
                None => adamantine_core::config::FilesConfig::default().summary_prompt,
            },
        },
        group_chat: existing.group_chat,
        appearance: existing.appearance,
        window: existing.window,
        unlock: existing.unlock,
    };

    Ok(adamantine_config::save(&cfg)?)
}

fn parse_f64_clamped(s: &str, min: f64, max: f64) -> Option<f64> {
    s.parse::<f64>().ok().map(|v| v.clamp(min, max))
}

fn parse_i64_clamped(s: &str, min: i64, max: i64) -> Option<i64> {
    s.parse::<i64>().ok().map(|v| v.clamp(min, max))
}

fn parse_u32_clamped(value: &str, min: u32, max: u32) -> u32 {
    value
        .trim()
        .parse::<u32>()
        .ok()
        .map(|v| v.clamp(min, max))
        .unwrap_or(min)
}

fn parse_usize_clamped(value: &str, min: usize, max: usize) -> usize {
    value
        .trim()
        .parse::<usize>()
        .ok()
        .map(|v| v.clamp(min, max))
        .unwrap_or(min)
}

fn parse_u8_clamped(value: &str, min: u8, max: u8) -> u8 {
    value
        .trim()
        .parse::<u8>()
        .ok()
        .map(|v| v.clamp(min, max))
        .unwrap_or(min)
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveConnectionConfig {
    api_url: String,
    tls_skip_verify: bool,
    auth: adamantine_core::config::Auth,
}

impl EffectiveConnectionConfig {
    pub fn from_config(
        cfg: &adamantine_core::config::Config,
        cli_overrides: &adamantine_core::config::CliOverrides,
    ) -> Self {
        Self {
            api_url: cli_overrides
                .api_url
                .as_deref()
                .unwrap_or(cfg.api_url())
                .to_owned(),
            tls_skip_verify: cli_overrides.tls_skip_verify || cfg.tls_skip_verify,
            auth: adamantine_core::config::resolve_auth(cfg, &cli_overrides.auth_overrides()),
        }
    }

    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    pub fn tls_skip_verify(&self) -> bool {
        self.tls_skip_verify
    }

    pub fn auth(&self) -> &adamantine_core::config::Auth {
        &self.auth
    }

    pub fn build_client(&self) -> ApiClient {
        ApiClient::new(&self.api_url, self.tls_skip_verify, self.auth.clone())
    }
}

pub struct RuntimeReloadState {
    pub config: adamantine_core::config::Config,
    pub instruct_preset: InstructPreset,
    pub reasoning_preset: Option<adamantine_core::preset::ReasoningPreset>,
    pub stop_tokens: Vec<String>,
    pub sampling: SamplingParams,
    pub summarization_enabled: bool,
    pub local_context_limit: usize,
    pub connection: EffectiveConnectionConfig,
}

/// Rebuilds runtime settings from `config.toml` and CLI overrides.
///
/// Returns `ConfigError` when the config file cannot be read or parsed.
pub fn load_runtime_reload_state(
    cli_overrides: &adamantine_core::config::CliOverrides,
) -> Result<RuntimeReloadState, adamantine_config::ConfigError> {
    let config = adamantine_config::load()?;
    let preset_name = cli_overrides
        .template
        .as_deref()
        .or(config.instruct_preset.as_deref())
        .unwrap_or("Mistral V3-Tekken");
    let instruct_preset = adamantine_core::preset::resolve_instruct_preset(
        preset_name,
        &adamantine_config::instruct_presets_dir(),
    );
    let reasoning_preset = config.reasoning_preset.as_deref().and_then(|n| {
        adamantine_core::preset::resolve_reasoning_preset(
            n,
            &adamantine_config::reasoning_presets_dir(),
        )
    });

    Ok(RuntimeReloadState {
        reasoning_preset,
        stop_tokens: instruct_preset.stop_tokens(),
        sampling: adamantine_core::sampling::SamplingParams::default()
            .with_overrides(&config.sampling)
            .with_overrides(&cli_overrides.sampling),
        summarization_enabled: config.summarization.enabled && !cli_overrides.no_summarize,
        local_context_limit: config.summarization.context_size,
        connection: EffectiveConnectionConfig::from_config(&config, cli_overrides),
        config,
        instruct_preset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::config::{CliOverrides, Config};

    #[test]
    fn non_empty_empty_string() {
        assert_eq!(non_empty(""), None);
    }

    #[test]
    fn non_empty_whitespace_only() {
        assert_eq!(non_empty("   "), None);
        assert_eq!(non_empty("\t\n"), None);
    }

    #[test]
    fn non_empty_with_surrounding_whitespace() {
        assert_eq!(non_empty("  hello  "), Some("  hello  ".to_owned()));
    }

    #[test]
    fn runtime_reload_state_applies_summarization_and_connection_overrides() {
        let dir = tempfile::TempDir::new().unwrap();
        adamantine_config::set_data_dir(dir.path().to_path_buf()).ok();

        let cfg = adamantine_core::config::Config {
            api_url: Some("http://config.example/v1".to_owned()),
            tls_skip_verify: false,
            summarization: adamantine_core::config::SummarizationConfig {
                enabled: true,
                api_url: None,
                context_size: 4096,
                trigger_percent: 10,
                keep_last: 4,
                prompt: "summarize".to_owned(),
            },
            ..adamantine_core::config::Config::default()
        };
        adamantine_config::save(&cfg).unwrap();

        let cli_overrides = CliOverrides {
            api_url: Some("http://override.example/v1".to_owned()),
            template: None,
            tls_skip_verify: true,
            sampling: adamantine_core::sampling::SamplingOverrides::default(),
            system_prompt: None,
            persona: None,
            characters: vec![],
            chat_mode: None,
            scenario: None,
            talkativeness: std::collections::HashMap::new(),
            author_note: None,
            author_note_depth: None,
            author_note_at_top: None,
            no_summarize: true,
            auth_type: None,
            auth_basic_username: None,
            auth_basic_password: None,
            auth_bearer_token: None,
            auth_header_name: None,
            auth_header_value: None,
            auth_query_name: None,
            auth_query_value: None,
        };

        let runtime = load_runtime_reload_state(&cli_overrides).unwrap();

        assert_eq!(runtime.connection.api_url, "http://override.example/v1");
        assert!(runtime.connection.tls_skip_verify);
        assert_eq!(runtime.local_context_limit, 4096);
        assert!(!runtime.summarization_enabled);
    }

    #[test]
    fn effective_connection_config_resolves_auth_overrides() {
        let cfg = Config {
            api_url: Some("http://config.example/v1".to_owned()),
            auth: adamantine_core::config::Auth::Bearer {
                token: "config-token".to_owned(),
            },
            ..Config::default()
        };
        let cli_overrides = CliOverrides {
            api_url: None,
            template: None,
            tls_skip_verify: false,
            sampling: adamantine_core::sampling::SamplingOverrides::default(),
            system_prompt: None,
            persona: None,
            characters: vec![],
            chat_mode: None,
            scenario: None,
            talkativeness: std::collections::HashMap::new(),
            author_note: None,
            author_note_depth: None,
            author_note_at_top: None,
            no_summarize: false,
            auth_type: Some(adamantine_core::config::AuthKind::Header),
            auth_basic_username: None,
            auth_basic_password: None,
            auth_bearer_token: None,
            auth_header_name: Some("X-Test-Auth".to_owned()),
            auth_header_value: Some("override-value".to_owned()),
            auth_query_name: None,
            auth_query_value: None,
        };

        let connection = EffectiveConnectionConfig::from_config(&cfg, &cli_overrides);

        assert_eq!(connection.api_url, "http://config.example/v1");
        assert_eq!(
            connection.auth,
            adamantine_core::config::Auth::Header {
                name: "X-Test-Auth".to_owned(),
                value: "override-value".to_owned(),
            }
        );
    }

    #[test]
    fn config_editor_round_trips_files_summarize_fields() {
        let dir = tempfile::TempDir::new().unwrap();
        adamantine_config::set_data_dir(dir.path().to_path_buf()).ok();

        let mut cfg = adamantine_core::config::Config::default();
        cfg.files.summarize_mode = adamantine_core::config::FileSummarizeMode::Lazy;
        cfg.files.summary_prompt = "Custom file summary prompt.".to_owned();

        let no_overrides = CliOverrides {
            api_url: None,
            template: None,
            tls_skip_verify: false,
            sampling: adamantine_core::sampling::SamplingOverrides::default(),
            system_prompt: None,
            persona: None,
            characters: vec![],
            chat_mode: None,
            scenario: None,
            talkativeness: std::collections::HashMap::new(),
            author_note: None,
            author_note_depth: None,
            author_note_at_top: None,
            no_summarize: false,
            auth_type: None,
            auth_basic_username: None,
            auth_basic_password: None,
            auth_bearer_token: None,
            auth_header_name: None,
            auth_header_value: None,
            auth_query_name: None,
            auth_query_value: None,
        };

        let sections = load_tabbed_config_sections(&cfg, &no_overrides);
        apply_tabbed_config_fields(&sections, cfg, &no_overrides).unwrap();

        let rebuilt = adamantine_config::load().unwrap();

        assert_eq!(
            rebuilt.files.summarize_mode,
            adamantine_core::config::FileSummarizeMode::Lazy
        );
        assert_eq!(rebuilt.files.summary_prompt, "Custom file summary prompt.");
    }
}
