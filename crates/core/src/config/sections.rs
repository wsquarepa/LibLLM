//! Configuration sub-sections: summarization, backup, file-ingestion, and group-chat settings.

use serde::{Deserialize, Serialize};

const DEFAULT_SUMMARIZATION_PROMPT: &str = "Summarize the following conversation. Preserve key decisions, important details, character information, and narrative developments. Be concise but comprehensive.";

pub const MAX_SUMMARIZATION_CONTEXT_SIZE: usize = 131_072;
const DEFAULT_CONTEXT_SIZE: usize = MAX_SUMMARIZATION_CONTEXT_SIZE;

const DEFAULT_TRIGGER_PERCENT: u8 = 90;
const DEFAULT_KEEP_LAST: usize = 4;

const DEFAULT_BACKUP_ENABLED: bool = true;
const DEFAULT_BACKUP_KEEP_ALL_DAYS: u32 = 7;
const DEFAULT_BACKUP_KEEP_DAILY_DAYS: u32 = 30;
const DEFAULT_BACKUP_KEEP_WEEKLY_DAYS: u32 = 90;
const DEFAULT_BACKUP_REBASE_THRESHOLD_PERCENT: u32 = 50;
const DEFAULT_BACKUP_REBASE_HARD_CEILING: u32 = 10;

fn default_summarization_enabled() -> bool {
    true
}

fn default_context_size() -> usize {
    DEFAULT_CONTEXT_SIZE
}

fn default_trigger_percent() -> u8 {
    DEFAULT_TRIGGER_PERCENT
}

fn default_keep_last() -> usize {
    DEFAULT_KEEP_LAST
}

fn default_summarization_prompt() -> String {
    DEFAULT_SUMMARIZATION_PROMPT.to_owned()
}

/// Auto-summarization settings, nested under `[summarization]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummarizationConfig {
    #[serde(default = "default_summarization_enabled")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub api_url: Option<String>,
    #[serde(default = "default_context_size")]
    pub context_size: usize,
    #[serde(default = "default_trigger_percent")]
    pub trigger_percent: u8,
    /// Number of most-recent units kept verbatim when condensing, where a unit is a user
    /// message with the file snapshots above it, or any other single message. Everything
    /// older since the last Summary is condensed, so later turns do not condense again after
    /// just a message or two. At least one unit is always kept.
    #[serde(default = "default_keep_last")]
    pub keep_last: usize,
    #[serde(default = "default_summarization_prompt")]
    pub prompt: String,
}

impl Default for SummarizationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            api_url: None,
            context_size: DEFAULT_CONTEXT_SIZE,
            trigger_percent: DEFAULT_TRIGGER_PERCENT,
            keep_last: DEFAULT_KEEP_LAST,
            prompt: DEFAULT_SUMMARIZATION_PROMPT.to_owned(),
        }
    }
}

impl SummarizationConfig {
    /// Clamp `trigger_percent` into `[1, 100]` at read time. Emits a one-shot warn when
    /// the stored value is out of range. Called at each use site instead of at load to
    /// avoid the loader's current "return defaults on parse error" contract.
    pub fn effective_trigger_percent(&self) -> u8 {
        if !(1..=100).contains(&self.trigger_percent) {
            tracing::warn!(
                value = self.trigger_percent,
                "summarization.trigger_percent out of range [1, 100]; clamping",
            );
        }
        self.trigger_percent.clamp(1, 100)
    }
}

/// Backup retention and rebase policy settings, nested under `[backup]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupConfig {
    #[serde(default = "BackupConfig::default_enabled")]
    pub enabled: bool,
    #[serde(default = "BackupConfig::default_keep_all_days")]
    pub keep_all_days: u32,
    #[serde(default = "BackupConfig::default_keep_daily_days")]
    pub keep_daily_days: u32,
    #[serde(default = "BackupConfig::default_keep_weekly_days")]
    pub keep_weekly_days: u32,
    #[serde(default = "BackupConfig::default_rebase_threshold_percent")]
    pub rebase_threshold_percent: u32,
    #[serde(default = "BackupConfig::default_rebase_hard_ceiling")]
    pub rebase_hard_ceiling: u32,
}

impl BackupConfig {
    fn default_enabled() -> bool {
        DEFAULT_BACKUP_ENABLED
    }
    fn default_keep_all_days() -> u32 {
        DEFAULT_BACKUP_KEEP_ALL_DAYS
    }
    fn default_keep_daily_days() -> u32 {
        DEFAULT_BACKUP_KEEP_DAILY_DAYS
    }
    fn default_keep_weekly_days() -> u32 {
        DEFAULT_BACKUP_KEEP_WEEKLY_DAYS
    }
    fn default_rebase_threshold_percent() -> u32 {
        DEFAULT_BACKUP_REBASE_THRESHOLD_PERCENT
    }
    fn default_rebase_hard_ceiling() -> u32 {
        DEFAULT_BACKUP_REBASE_HARD_CEILING
    }
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_BACKUP_ENABLED,
            keep_all_days: DEFAULT_BACKUP_KEEP_ALL_DAYS,
            keep_daily_days: DEFAULT_BACKUP_KEEP_DAILY_DAYS,
            keep_weekly_days: DEFAULT_BACKUP_KEEP_WEEKLY_DAYS,
            rebase_threshold_percent: DEFAULT_BACKUP_REBASE_THRESHOLD_PERCENT,
            rebase_hard_ceiling: DEFAULT_BACKUP_REBASE_HARD_CEILING,
        }
    }
}

const DEFAULT_FILES_ENABLED: bool = true;
const DEFAULT_FILES_PER_FILE_BYTES: usize = 524_288;
const DEFAULT_FILES_PER_MESSAGE_BYTES: usize = 4_194_304;

fn default_files_enabled() -> bool {
    DEFAULT_FILES_ENABLED
}

fn default_files_per_file_bytes() -> usize {
    DEFAULT_FILES_PER_FILE_BYTES
}

fn default_files_per_message_bytes() -> usize {
    DEFAULT_FILES_PER_MESSAGE_BYTES
}

const DEFAULT_FILES_SUMMARY_PROMPT: &str = "Summarize this file. Focus on its purpose, structure, and key facts useful for answering questions about its contents. Be concise.";

fn default_files_summary_prompt() -> String {
    DEFAULT_FILES_SUMMARY_PROMPT.to_owned()
}

/// File-ingestion size caps and feature toggle, nested under `[files]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilesConfig {
    #[serde(default = "default_files_enabled")]
    pub enabled: bool,
    #[serde(default = "default_files_per_file_bytes")]
    pub per_file_bytes: usize,
    #[serde(default = "default_files_per_message_bytes")]
    pub per_message_bytes: usize,
    #[serde(default = "default_files_summary_prompt")]
    pub summary_prompt: String,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_FILES_ENABLED,
            per_file_bytes: DEFAULT_FILES_PER_FILE_BYTES,
            per_message_bytes: DEFAULT_FILES_PER_MESSAGE_BYTES,
            summary_prompt: DEFAULT_FILES_SUMMARY_PROMPT.to_owned(),
        }
    }
}

fn default_max_consecutive_turns() -> u32 {
    6
}

/// Group-chat orchestration settings, nested under `[group_chat]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupChatConfig {
    #[serde(default = "default_max_consecutive_turns")]
    pub max_consecutive_turns: u32,
    /// Short system message injected just before the assistant turn opens, naming the
    /// active speaker. Mirrors SillyTavern's `group_nudge_prompt` (default
    /// `[Write the next reply only as {{char}}.]`). Empty string disables.
    /// `{{char}}` and `{{user}}` macros are substituted at prompt-build time.
    #[serde(default = "default_group_nudge_prompt")]
    pub nudge_prompt: String,
}

impl Default for GroupChatConfig {
    fn default() -> Self {
        Self {
            max_consecutive_turns: default_max_consecutive_turns(),
            nudge_prompt: default_group_nudge_prompt(),
        }
    }
}

fn default_group_nudge_prompt() -> String {
    "[Write the next reply only as {{char}}.]".to_owned()
}

impl GroupChatConfig {
    /// The largest `max_consecutive_turns`. The smallest is 1.
    pub const MAX_CONSECUTIVE_TURNS_LIMIT: u32 = 50;

    /// Clamp `max_consecutive_turns` into 1 to [`Self::MAX_CONSECUTIVE_TURNS_LIMIT`] at read
    /// time. Emits a warn when the stored value is out of range. Called at each use site instead
    /// of at load to avoid the loader's current "return defaults on parse error" contract.
    pub fn effective_max_consecutive_turns(&self) -> u32 {
        if !(1..=Self::MAX_CONSECUTIVE_TURNS_LIMIT).contains(&self.max_consecutive_turns) {
            tracing::warn!(
                value = self.max_consecutive_turns,
                min = 1,
                max = Self::MAX_CONSECUTIVE_TURNS_LIMIT,
                "group_chat.max_consecutive_turns out of range; clamping",
            );
        }
        self.max_consecutive_turns
            .clamp(1, Self::MAX_CONSECUTIVE_TURNS_LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn a_partly_filled_section_takes_the_default_of_each_key_left_out() {
        let config: Config = toml::from_str(
            r#"
            [summarization]
            keep_last = 9
            [backup]
            keep_all_days = 14
            [files]
            per_file_bytes = 1024
            [group_chat]
            max_consecutive_turns = 12
            "#,
        )
        .unwrap();

        let summarization = config.summarization;
        assert!(summarization.enabled);
        assert_eq!(summarization.api_url, None);
        assert_eq!(summarization.context_size, 131_072);
        assert_eq!(summarization.trigger_percent, 90);
        assert_eq!(summarization.keep_last, 9);
        assert_eq!(
            summarization.prompt,
            "Summarize the following conversation. Preserve key decisions, important details, \
             character information, and narrative developments. Be concise but comprehensive."
        );
        assert_eq!(
            config.backup,
            BackupConfig {
                enabled: true,
                keep_all_days: 14,
                keep_daily_days: 30,
                keep_weekly_days: 90,
                rebase_threshold_percent: 50,
                rebase_hard_ceiling: 10,
            }
        );
        assert!(config.files.enabled);
        assert_eq!(config.files.per_file_bytes, 1024);
        assert_eq!(config.files.per_message_bytes, 4_194_304);
        assert_eq!(
            config.files.summary_prompt,
            "Summarize this file. Focus on its purpose, structure, and key facts useful for \
             answering questions about its contents. Be concise."
        );
        assert_eq!(config.group_chat.max_consecutive_turns, 12);
        assert_eq!(
            config.group_chat.nudge_prompt,
            "[Write the next reply only as {{char}}.]"
        );

        for empty in ["", "[summarization]\n[backup]\n[files]\n[group_chat]\n"] {
            let config: Config = toml::from_str(empty).unwrap();
            assert_eq!(config.summarization.keep_last, 4, "{empty:?}");
            assert_eq!(config.backup.keep_all_days, 7, "{empty:?}");
            assert_eq!(config.files.per_file_bytes, 524_288, "{empty:?}");
            assert_eq!(config.group_chat.max_consecutive_turns, 6, "{empty:?}");
        }
    }

    #[test]
    fn the_consecutive_replies_cap_is_clamped_into_1_to_50() {
        for (stored, effective) in [(0, 1), (1, 1), (25, 25), (50, 50), (51, 50), (u32::MAX, 50)] {
            let config = GroupChatConfig {
                max_consecutive_turns: stored,
                ..Default::default()
            };
            assert_eq!(
                config.effective_max_consecutive_turns(),
                effective,
                "{stored}"
            );
        }
    }
}
