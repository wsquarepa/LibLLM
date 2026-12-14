//! What Settings offers: its sections, the rows each one holds and which rows a search keeps.

use adamantine_app::settings::{NumberSetting, PromptKind};
use adamantine_core::config::AuthKind;
use adamantine_core::preset::PresetKind;
use gpui::SharedString;

use super::field::Field;
use crate::keyboard::MODIFIER_ENTER_LABEL;

/// The key that sends a message from the composer, as the "Send with Enter" switch sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SendKey {
    Enter,
    ShiftEnter,
}

impl SendKey {
    pub(super) fn of(send_with_enter: bool) -> Self {
        if send_with_enter {
            SendKey::Enter
        } else {
            SendKey::ShiftEnter
        }
    }
}

/// A section of Settings, listed in the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Connection,
    Appearance,
    Generation,
    DataSecurity,
    About,
}

impl Section {
    /// Every section, in the rail's order.
    pub const ALL: [Section; 6] = [
        Section::General,
        Section::Connection,
        Section::Appearance,
        Section::Generation,
        Section::DataSecurity,
        Section::About,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Connection => "Connection",
            Section::Appearance => "Appearance",
            Section::Generation => "Generation",
            Section::DataSecurity => "Data & security",
            Section::About => "About",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Section::General => "general",
            Section::Connection => "connection",
            Section::Appearance => "appearance",
            Section::Generation => "generation",
            Section::DataSecurity => "data-security",
            Section::About => "about",
        }
    }
}

/// What "Require OS sign-in to unlock" says it does: the check this platform runs, and that it
/// stops this app only, not other programs that read the credential store (ADR-0026).
#[cfg(target_os = "macos")]
const OS_SIGN_IN_DESCRIPTION: &str = "Asks for Touch ID or your Mac password before using the \
    remembered key. Stops use of this app, not other programs that can read your keychain.";
#[cfg(windows)]
const OS_SIGN_IN_DESCRIPTION: &str = "Asks for Windows Hello before using the remembered key. \
    Stops use of this app, not other programs that can read your saved credentials.";
#[cfg(not(any(target_os = "macos", windows)))]
const OS_SIGN_IN_DESCRIPTION: &str = "Asks polkit before using the remembered key. Stops use of \
    this app, not other programs that can read your keyring.";

/// One setting, or one action, as a line of a section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    SendWithEnter,
    ShowThinking,
    DefaultPersona,
    /// The theme the window shows.
    Theme,
    /// How much of the chat pane the messages and the composer take.
    ChatWidth,
    ApiUrl,
    Authentication,
    AuthField(Field),
    TlsSkipVerify,
    TestConnection,
    DefaultPreset(PresetKind),
    ServerTemplateMatch,
    DismissedTemplates,
    FilesEnabled,
    Number(NumberSetting),
    Prompt(PromptKind),
    CondensingEnabled,
    SummaryApiUrl,
    Passkey,
    RememberedDevice,
    OsSignIn,
    BackUpNow,
    Verify,
    RebuildIndex,
    ReplaceDatabase,
    ExportDatabase,
    BackupPoints,
    BackupsEnabled,
    Version,
    UpdateChannel,
}

impl Row {
    pub(super) fn title(self) -> &'static str {
        match self {
            Row::SendWithEnter => "Send with Enter",
            Row::ShowThinking => "Show thinking by default",
            Row::DefaultPersona => "Default persona",
            Row::Theme => "Theme",
            Row::ChatWidth => "Chat width",
            Row::ApiUrl => Field::ApiUrl.label(),
            Row::Authentication => "Authentication",
            Row::AuthField(field) => field.label(),
            Row::TlsSkipVerify => "Skip TLS certificate verification",
            Row::TestConnection => "Test connection",
            Row::DefaultPreset(PresetKind::Instruct) => "Instruct preset",
            Row::DefaultPreset(PresetKind::Context) => "Context preset",
            Row::DefaultPreset(PresetKind::Reasoning) => "Reasoning preset",
            Row::ServerTemplateMatch => "Server template match",
            Row::DismissedTemplates => "Dismissed template suggestions",
            Row::FilesEnabled => "Allow attachments",
            Row::Number(NumberSetting::PerFileBytes) => "Per-file limit",
            Row::Number(NumberSetting::PerMessageBytes) => "Per-message limit",
            Row::Prompt(PromptKind::File) => "File summary prompt",
            Row::Number(NumberSetting::ContextSize) => "Context size",
            Row::CondensingEnabled => "Condense long conversations",
            Row::Number(NumberSetting::TriggerPercent) => "Trigger at % of context",
            Row::Number(NumberSetting::KeptMessages) => "Messages kept verbatim",
            Row::Number(NumberSetting::MaxConsecutiveReplies) => "Max consecutive replies",
            Row::SummaryApiUrl => "Summary API URL",
            Row::Prompt(PromptKind::Conversation) => "Conversation summary prompt",
            Row::Prompt(PromptKind::SpeakerNudge) => "Speaker nudge",
            Row::Passkey => "Passkey",
            Row::RememberedDevice => "Remembered device",
            Row::OsSignIn => "Require OS sign-in to unlock",
            Row::BackUpNow => "Back up now",
            Row::Verify => "Verify",
            Row::RebuildIndex => "Rebuild index",
            Row::ReplaceDatabase => "Replace database from file…",
            Row::ExportDatabase => "Export database…",
            Row::BackupPoints => "Backup points",
            Row::BackupsEnabled => "Enabled",
            Row::Number(NumberSetting::KeepAllDays) => "Keep all (days)",
            Row::Number(NumberSetting::KeepDailyDays) => "Keep daily (days)",
            Row::Number(NumberSetting::KeepWeeklyDays) => "Keep weekly (days)",
            Row::Number(NumberSetting::RebaseThresholdPercent) => "Rebase threshold (%)",
            Row::Number(NumberSetting::RebaseHardCeiling) => "Rebase ceiling",
            Row::Version => "Version",
            Row::UpdateChannel => "Update channel",
        }
    }

    /// The heading of the group this row belongs to. The rows of a group are next to each other
    /// in their section.
    pub(super) fn heading(self) -> &'static str {
        match self {
            Row::SendWithEnter | Row::ShowThinking | Row::DefaultPersona => "Sessions",
            Row::Theme => "Themes",
            Row::ChatWidth => "Layout",
            Row::ApiUrl => "Server",
            Row::Authentication | Row::AuthField(_) => "Authentication",
            Row::TlsSkipVerify | Row::TestConnection => "Verification",
            Row::DefaultPreset(_) => "Default presets",
            Row::ServerTemplateMatch | Row::DismissedTemplates => "Server template",
            Row::FilesEnabled
            | Row::Number(NumberSetting::PerFileBytes | NumberSetting::PerMessageBytes)
            | Row::Prompt(PromptKind::File) => "Attachments",
            Row::Number(
                NumberSetting::ContextSize
                | NumberSetting::TriggerPercent
                | NumberSetting::KeptMessages,
            )
            | Row::CondensingEnabled
            | Row::SummaryApiUrl
            | Row::Prompt(PromptKind::Conversation) => "Context",
            Row::Number(NumberSetting::MaxConsecutiveReplies)
            | Row::Prompt(PromptKind::SpeakerNudge) => "Group chats",
            Row::Passkey | Row::RememberedDevice | Row::OsSignIn => "Encryption",
            Row::BackUpNow
            | Row::Verify
            | Row::RebuildIndex
            | Row::ReplaceDatabase
            | Row::ExportDatabase
            | Row::BackupPoints => "Backups",
            Row::BackupsEnabled
            | Row::Number(
                NumberSetting::KeepAllDays
                | NumberSetting::KeepDailyDays
                | NumberSetting::KeepWeeklyDays
                | NumberSetting::RebaseThresholdPercent
                | NumberSetting::RebaseHardCeiling,
            ) => "Retention",
            Row::Version | Row::UpdateChannel => "This build",
        }
    }

    /// The line under the title that says what the setting does. "Send with Enter" says what
    /// the keys do with `send_key`, the key its switch sets.
    pub(super) fn description(self, send_key: SendKey) -> SharedString {
        let text = match self {
            Row::SendWithEnter => match send_key {
                SendKey::Enter => "Shift+Enter inserts a new line",
                SendKey::ShiftEnter => {
                    return format!("{MODIFIER_ENTER_LABEL} sends, and Enter inserts a new line")
                        .into();
                }
            },
            Row::ShowThinking => r#"Expand "Thought for Ns" blocks when they arrive"#,
            Row::DefaultPersona => "The persona new chats start with",
            Row::Theme => "Default follows the OS appearance",
            Row::ChatWidth => "How much of the chat pane the messages and composer take",
            Row::ApiUrl => Field::ApiUrl.description(),
            Row::Authentication => "How requests sign in to the server",
            Row::AuthField(field) => field.description(),
            Row::TlsSkipVerify => "Accept certificates that cannot be verified",
            Row::TestConnection => "Check that the server answers",
            Row::DefaultPreset(PresetKind::Instruct) => "The chat template of every prompt",
            Row::DefaultPreset(PresetKind::Context) => "How each prompt is put together",
            Row::DefaultPreset(PresetKind::Reasoning) => "How a model's thinking is recognised",
            Row::ServerTemplateMatch => "Suggest or switch instruct presets",
            Row::DismissedTemplates => "Templates whose suggestion is not shown again",
            Row::FilesEnabled => "Attach files from the dialog, by drop and by paste",
            Row::Number(NumberSetting::PerFileBytes) => "The largest single file, in bytes",
            Row::Number(NumberSetting::PerMessageBytes) => {
                "The most one message's files may total, in bytes"
            }
            Row::Prompt(PromptKind::File) => {
                "How a file is summarized when a conversation is condensed"
            }
            Row::Number(NumberSetting::ContextSize) => {
                "In tokens; a smaller size the server reports wins"
            }
            Row::CondensingEnabled => "Summarize older messages as a conversation nears the limit",
            Row::Number(number @ NumberSetting::TriggerPercent) => {
                return format!(
                    "Condense at this share of the context size, {}",
                    number.range()
                )
                .into();
            }
            Row::Number(number @ NumberSetting::KeptMessages) => {
                return format!("Newest messages left word for word, {}", number.range()).into();
            }
            Row::Number(number @ NumberSetting::MaxConsecutiveReplies) => {
                return format!(
                    "Replies in a row before a group waits for you, {}",
                    number.range()
                )
                .into();
            }
            Row::SummaryApiUrl => "Empty uses the main API URL",
            Row::Prompt(PromptKind::Conversation) => "How the conversation is summarized",
            Row::Prompt(PromptKind::SpeakerNudge) => {
                "Sent before each group reply; empty sends none"
            }
            Row::Passkey => "Encrypts everything in this data directory",
            Row::RememberedDevice => "Unlocks here without asking for the passkey",
            Row::OsSignIn => OS_SIGN_IN_DESCRIPTION,
            Row::BackUpNow => "Takes a backup point, even with automatic backups off",
            Row::Verify => {
                "Checks that every backup file is intact; a full check also replays every chain"
            }
            Row::RebuildIndex => {
                "Reconstructs the backup index from the backup files, after copying it aside"
            }
            Row::ReplaceDatabase => {
                "Loads a copy made by Export database or admc db dump, after taking a backup"
            }
            Row::ExportDatabase => "Saves a decrypted SQLite copy of the whole database",
            Row::BackupPoints => "Newest first",
            Row::BackupsEnabled => "Back up automatically on closing and while the app runs",
            Row::Number(NumberSetting::KeepAllDays) => {
                "Every backup point younger than this is kept"
            }
            Row::Number(NumberSetting::KeepDailyDays) => {
                "Until this age, the newest point of each day is kept"
            }
            Row::Number(NumberSetting::KeepWeeklyDays) => {
                "Until this age the newest of each week, then of each month"
            }
            Row::Number(NumberSetting::RebaseThresholdPercent) => {
                "A diff this large, against its base, starts a new base"
            }
            Row::Number(NumberSetting::RebaseHardCeiling) => {
                "A new base is taken after this many diffs"
            }
            Row::Version => "The release of this app you are running",
            Row::UpdateChannel => "Which releases update checks look at",
        };
        text.into()
    }

    /// What a search matches besides the title.
    fn keywords(self) -> &'static str {
        match self {
            // "Password" or "Token" alone does not say what it belongs to.
            Row::AuthField(_) => Row::Authentication.title(),
            Row::RememberedDevice => "Forget this device",
            // "Enabled" alone does not say what it switches on.
            Row::BackupsEnabled => "Automatic backups",
            _ => "",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Row::SendWithEnter => "send-with-enter",
            Row::ShowThinking => "show-thinking",
            Row::DefaultPersona => "default-persona",
            Row::Theme => "theme",
            Row::ChatWidth => "chat-width",
            Row::ApiUrl => "api-url",
            Row::Authentication => "authentication",
            Row::AuthField(field) => field.selector(),
            Row::TlsSkipVerify => "tls",
            Row::TestConnection => "test-connection",
            Row::DefaultPreset(PresetKind::Instruct) => "instruct-preset",
            Row::DefaultPreset(PresetKind::Context) => "context-preset",
            Row::DefaultPreset(PresetKind::Reasoning) => "reasoning-preset",
            Row::ServerTemplateMatch => "server-template-match",
            Row::DismissedTemplates => "dismissed-templates",
            Row::FilesEnabled => "files-enabled",
            Row::Number(NumberSetting::PerFileBytes) => "per-file-limit",
            Row::Number(NumberSetting::PerMessageBytes) => "per-message-limit",
            Row::Prompt(PromptKind::File) => "file-summary-prompt",
            Row::Number(NumberSetting::ContextSize) => "context-size",
            Row::CondensingEnabled => "condensing-enabled",
            Row::Number(NumberSetting::TriggerPercent) => "trigger-percent",
            Row::Number(NumberSetting::KeptMessages) => "kept-messages",
            Row::Number(NumberSetting::MaxConsecutiveReplies) => "max-consecutive-replies",
            Row::SummaryApiUrl => "summary-api-url",
            Row::Prompt(PromptKind::Conversation) => "conversation-summary-prompt",
            Row::Prompt(PromptKind::SpeakerNudge) => "speaker-nudge",
            Row::Passkey => "passkey",
            Row::RememberedDevice => "remembered-device",
            Row::OsSignIn => "os-sign-in",
            Row::BackUpNow => "back-up-now",
            Row::Verify => "verify",
            Row::RebuildIndex => "rebuild-index",
            Row::ReplaceDatabase => "replace-database",
            Row::ExportDatabase => "export-database",
            Row::BackupPoints => "backup-points",
            Row::BackupsEnabled => "backups-enabled",
            Row::Number(NumberSetting::KeepAllDays) => "keep-all-days",
            Row::Number(NumberSetting::KeepDailyDays) => "keep-daily-days",
            Row::Number(NumberSetting::KeepWeeklyDays) => "keep-weekly-days",
            Row::Number(NumberSetting::RebaseThresholdPercent) => "rebase-threshold-percent",
            Row::Number(NumberSetting::RebaseHardCeiling) => "rebase-hard-ceiling",
            Row::Version => "version",
            Row::UpdateChannel => "update-channel",
        }
    }

    fn matches(self, lowercase_query: &str) -> bool {
        [self.title(), self.keywords()]
            .iter()
            .any(|text| text.to_lowercase().contains(lowercase_query))
    }
}

/// What decides which of the conditional rows exist.
#[derive(Clone, Copy, Debug)]
pub(super) struct Conditions {
    pub(super) auth: AuthKind,
    pub(super) device_remembered: bool,
}

/// The rows of `section`, top to bottom.
pub(super) fn section_rows(section: Section, conditions: Conditions) -> Vec<Row> {
    match section {
        Section::General => vec![Row::SendWithEnter, Row::ShowThinking, Row::DefaultPersona],
        Section::Connection => {
            let fields = Field::AUTH
                .into_iter()
                .filter(|field| field.belongs_to(conditions.auth))
                .map(Row::AuthField);
            [Row::ApiUrl, Row::Authentication]
                .into_iter()
                .chain(fields)
                .chain([Row::TlsSkipVerify, Row::TestConnection])
                .collect()
        }
        Section::Appearance => vec![Row::Theme, Row::ChatWidth],
        Section::Generation => [
            PresetKind::Instruct,
            PresetKind::Context,
            PresetKind::Reasoning,
        ]
        .map(Row::DefaultPreset)
        .into_iter()
        .chain([
            Row::ServerTemplateMatch,
            Row::DismissedTemplates,
            Row::FilesEnabled,
            Row::Number(NumberSetting::PerFileBytes),
            Row::Number(NumberSetting::PerMessageBytes),
            Row::Prompt(PromptKind::File),
            Row::Number(NumberSetting::ContextSize),
            Row::CondensingEnabled,
            Row::Number(NumberSetting::TriggerPercent),
            Row::Number(NumberSetting::KeptMessages),
            Row::SummaryApiUrl,
            Row::Prompt(PromptKind::Conversation),
            Row::Number(NumberSetting::MaxConsecutiveReplies),
            Row::Prompt(PromptKind::SpeakerNudge),
        ])
        .collect(),
        Section::DataSecurity => std::iter::once(Row::Passkey)
            .chain(
                conditions
                    .device_remembered
                    .then_some([Row::RememberedDevice, Row::OsSignIn])
                    .into_iter()
                    .flatten(),
            )
            .chain([
                Row::BackUpNow,
                Row::Verify,
                Row::RebuildIndex,
                Row::ReplaceDatabase,
                Row::ExportDatabase,
                Row::BackupPoints,
                Row::BackupsEnabled,
                Row::Number(NumberSetting::KeepAllDays),
                Row::Number(NumberSetting::KeepDailyDays),
                Row::Number(NumberSetting::KeepWeeklyDays),
                Row::Number(NumberSetting::RebaseThresholdPercent),
                Row::Number(NumberSetting::RebaseHardCeiling),
            ])
            .collect(),
        Section::About => vec![Row::Version, Row::UpdateChannel],
    }
}

/// The rows `query` keeps, by section in the rail's order. A section that keeps none is left out.
pub(super) fn matching_rows(query: &str, conditions: Conditions) -> Vec<(Section, Vec<Row>)> {
    let query = query.to_lowercase();
    Section::ALL
        .into_iter()
        .map(|section| {
            let mut rows = section_rows(section, conditions);
            rows.retain(|row| row.matches(&query));
            (section, rows)
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

/// The section to select while `matches` is on screen: the one already selected if it has a
/// match, else the first that has one.
pub(super) fn selection_for(selected: Section, matches: &[(Section, Vec<Row>)]) -> Section {
    if matches.iter().any(|(section, _)| *section == selected) {
        selected
    } else {
        matches.first().map_or(selected, |(section, _)| *section)
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::AuthKind;

    use super::{
        Conditions, Field, NumberSetting, Row, Section, SendKey, matching_rows, section_rows,
        selection_for,
    };

    const NOTHING: Conditions = Conditions {
        auth: AuthKind::None,
        device_remembered: false,
    };

    #[test]
    fn a_description_names_the_values_its_number_accepts() {
        for (number, range) in [
            (NumberSetting::TriggerPercent, ", 1 to 100"),
            (NumberSetting::KeptMessages, ", at least 1"),
            (NumberSetting::MaxConsecutiveReplies, ", 1 to 50"),
        ] {
            let description = Row::Number(number).description(SendKey::Enter);
            assert!(description.ends_with(range), "{description}");
        }
    }

    #[test]
    fn only_the_fields_of_the_chosen_authentication_have_rows() {
        let basic = Conditions {
            auth: AuthKind::Basic,
            ..NOTHING
        };

        assert_eq!(
            section_rows(Section::Connection, basic),
            [
                Row::ApiUrl,
                Row::Authentication,
                Row::AuthField(Field::BasicUsername),
                Row::AuthField(Field::BasicPassword),
                Row::TlsSkipVerify,
                Row::TestConnection,
            ]
        );
    }

    #[test]
    fn a_remembered_device_adds_its_row_and_the_os_sign_in_row_below_it() {
        let remembered = Conditions {
            device_remembered: true,
            ..NOTHING
        };

        assert_eq!(
            section_rows(Section::DataSecurity, NOTHING)[..2],
            [Row::Passkey, Row::BackUpNow]
        );
        assert_eq!(
            section_rows(Section::DataSecurity, remembered)[..4],
            [
                Row::Passkey,
                Row::RememberedDevice,
                Row::OsSignIn,
                Row::BackUpNow
            ]
        );
    }

    #[test]
    fn replace_database_from_file_follows_rebuild_index_in_the_backups_group() {
        let rows = section_rows(Section::DataSecurity, NOTHING);

        let at = rows
            .iter()
            .position(|&row| row == Row::ReplaceDatabase)
            .expect("the row is listed");
        assert_eq!(rows[at - 1], Row::RebuildIndex);
        assert_eq!(Row::ReplaceDatabase.heading(), "Backups");
    }

    #[test]
    fn export_database_follows_replace_database_from_file_in_the_backups_group() {
        let rows = section_rows(Section::DataSecurity, NOTHING);

        let at = rows
            .iter()
            .position(|&row| row == Row::ExportDatabase)
            .expect("the row is listed");
        assert_eq!(rows[at - 1], Row::ReplaceDatabase);
        assert_eq!(Row::ExportDatabase.heading(), "Backups");
    }

    #[test]
    fn generation_ends_with_the_attachments_context_and_group_chats_groups() {
        let rows = section_rows(Section::Generation, NOTHING);

        let headings: Vec<_> = rows
            .chunk_by(|a, b| a.heading() == b.heading())
            .map(|group| group[0].heading())
            .collect();
        assert_eq!(
            headings,
            [
                "Default presets",
                "Server template",
                "Attachments",
                "Context",
                "Group chats"
            ]
        );
        let server_template: Vec<_> = rows[3..5].iter().map(|row| row.title()).collect();
        assert_eq!(
            server_template,
            ["Server template match", "Dismissed template suggestions"]
        );
        let titles: Vec<_> = rows[5..].iter().map(|row| row.title()).collect();
        assert_eq!(
            titles,
            [
                "Allow attachments",
                "Per-file limit",
                "Per-message limit",
                "File summary prompt",
                "Context size",
                "Condense long conversations",
                "Trigger at % of context",
                "Messages kept verbatim",
                "Summary API URL",
                "Conversation summary prompt",
                "Max consecutive replies",
                "Speaker nudge",
            ]
        );
    }

    #[test]
    fn a_search_ignores_case_and_finds_authentication_fields_by_what_they_belong_to() {
        let bearer = Conditions {
            auth: AuthKind::Bearer,
            ..NOTHING
        };

        assert_eq!(
            matching_rows("AUTHENTICATION", bearer),
            [(
                Section::Connection,
                vec![Row::Authentication, Row::AuthField(Field::BearerToken)]
            )]
        );
    }

    #[test]
    fn a_search_does_not_match_section_names() {
        assert_eq!(matching_rows("general", NOTHING), []);
    }

    #[test]
    fn the_selection_moves_only_when_the_selected_section_has_no_match() {
        let matches = matching_rows("ver", NOTHING);

        assert_eq!(selection_for(Section::About, &matches), Section::About);
        assert_eq!(
            selection_for(Section::General, &matches),
            Section::Connection
        );
        assert_eq!(selection_for(Section::General, &[]), Section::General);
    }
}
