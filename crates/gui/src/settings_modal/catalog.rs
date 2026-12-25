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

/// `text` with its first letter in upper case.
pub(super) fn sentence_case(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(letters)
        .collect()
}

/// The heading over the authentication rows, which also names their select, titled "Method".
pub(super) const AUTHENTICATION_HEADING: &str = "Authentication";
/// The heading over what makes, checks and replaces backups.
pub(super) const BACKUPS_HEADING: &str = "Backups";

/// What "Require OS sign-in to unlock" says it does: the check this platform runs, and that it
/// stops this app only, not other programs that read the credential store (ADR-0026).
#[cfg(target_os = "macos")]
const OS_SIGN_IN_DESCRIPTION: &str = "Asks for Touch ID or your Mac password before using the \
    remembered key. Other programs can still read your keychain.";
#[cfg(windows)]
const OS_SIGN_IN_DESCRIPTION: &str = "Asks for Windows Hello before using the remembered key. \
    Other programs can still read your saved credentials.";
#[cfg(not(any(target_os = "macos", windows)))]
const OS_SIGN_IN_DESCRIPTION: &str = "Asks you to sign in to your system before using the \
    remembered key. Other programs can still read your keyring.";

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
            Row::Authentication => "Method",
            Row::AuthField(field) => field.label(),
            Row::TlsSkipVerify => "Skip TLS certificate verification",
            Row::TestConnection => "Test connection",
            Row::DefaultPreset(PresetKind::Instruct) => "Instruct preset",
            Row::DefaultPreset(PresetKind::Context) => "Context preset",
            Row::DefaultPreset(PresetKind::Reasoning) => "Reasoning preset",
            Row::ServerTemplateMatch => "When the server's template matches another preset",
            Row::DismissedTemplates => "Dismissed template suggestions",
            Row::FilesEnabled => "Allow attachments",
            Row::Number(NumberSetting::PerFileBytes) => "Per-file limit (KB)",
            Row::Number(NumberSetting::PerMessageBytes) => "Per-message limit (KB)",
            Row::Prompt(PromptKind::File) => "File summary prompt",
            Row::Number(NumberSetting::ContextSize) => "Context size",
            Row::CondensingEnabled => "Condense long conversations",
            Row::Number(NumberSetting::TriggerPercent) => "Condense at % of context",
            Row::Number(NumberSetting::KeptMessages) => "Messages kept verbatim",
            Row::Number(NumberSetting::MaxConsecutiveReplies) => "Max consecutive replies",
            Row::SummaryApiUrl => "Summary API URL",
            Row::Prompt(PromptKind::Conversation) => "Conversation summary prompt",
            Row::Prompt(PromptKind::SpeakerNudge) => "Speaker nudge",
            Row::Passkey => "Passkey",
            Row::RememberedDevice => "Remembered device",
            Row::OsSignIn => "Require OS sign-in to unlock",
            Row::BackUpNow => "Back up now",
            Row::Verify => "Check backups",
            Row::RebuildIndex => "Rebuild index",
            Row::ReplaceDatabase => "Replace database",
            Row::ExportDatabase => "Export database",
            Row::BackupPoints => "Backup points",
            Row::BackupsEnabled => "Automatic backups",
            Row::Number(NumberSetting::KeepAllDays) => "Keep all (days)",
            Row::Number(NumberSetting::KeepDailyDays) => "Keep daily (days)",
            Row::Number(NumberSetting::KeepWeeklyDays) => "Keep weekly (days)",
            Row::Number(NumberSetting::RebaseThresholdPercent) => "New full backup at (%)",
            Row::Number(NumberSetting::RebaseHardCeiling) => "Changes between full backups",
            Row::Version => "Version",
            Row::UpdateChannel => "Update channel",
        }
    }

    /// The heading of the group this row belongs to, or `None` in a section that is one group,
    /// whose name already says what its rows are. The rows of a group are next to each other in
    /// their section.
    pub(super) fn heading(self) -> Option<&'static str> {
        Some(match self {
            Row::SendWithEnter
            | Row::ShowThinking
            | Row::DefaultPersona
            | Row::Theme
            | Row::ChatWidth
            | Row::Version
            | Row::UpdateChannel => return None,
            Row::ApiUrl | Row::TlsSkipVerify | Row::TestConnection => "Server",
            Row::Authentication | Row::AuthField(_) => AUTHENTICATION_HEADING,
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
            Row::BackupsEnabled
            | Row::BackUpNow
            | Row::Verify
            | Row::RebuildIndex
            | Row::ReplaceDatabase
            | Row::ExportDatabase => BACKUPS_HEADING,
            Row::Number(
                NumberSetting::KeepAllDays
                | NumberSetting::KeepDailyDays
                | NumberSetting::KeepWeeklyDays
                | NumberSetting::RebaseThresholdPercent
                | NumberSetting::RebaseHardCeiling,
            ) => "Retention",
            // The list under it has no other title.
            Row::BackupPoints => "Backup points",
        })
    }

    /// The line under the title that says what the setting does, empty where the title says it.
    /// "Send with Enter" says what the keys do with `send_key`, the key its switch sets.
    pub(super) fn description(self, send_key: SendKey) -> SharedString {
        let text = match self {
            Row::SendWithEnter => match send_key {
                SendKey::Enter => "Shift+Enter inserts a new line",
                SendKey::ShiftEnter => {
                    return format!("{MODIFIER_ENTER_LABEL} sends, and Enter inserts a new line")
                        .into();
                }
            },
            Row::ShowThinking | Row::DefaultPersona | Row::ChatWidth => "",
            Row::Theme => "Default follows the OS appearance",
            Row::ApiUrl => "Where to reach your llama.cpp server",
            Row::Authentication | Row::AuthField(_) | Row::TlsSkipVerify | Row::TestConnection => {
                ""
            }
            Row::DefaultPreset(PresetKind::Instruct) => "The chat template of every prompt",
            Row::DefaultPreset(PresetKind::Context) => "How each prompt is put together",
            Row::DefaultPreset(PresetKind::Reasoning) => "How a model's thinking is recognised",
            Row::ServerTemplateMatch => "",
            Row::DismissedTemplates => "Templates whose suggestion is not shown again",
            Row::FilesEnabled
            | Row::Number(NumberSetting::PerFileBytes | NumberSetting::PerMessageBytes) => "",
            Row::Prompt(PromptKind::File) => {
                "How a file is summarized when a conversation is condensed"
            }
            Row::Number(NumberSetting::ContextSize) => {
                "In tokens. If the server allows less, its limit is used."
            }
            Row::CondensingEnabled => "Summarize older messages as a conversation nears the limit",
            Row::Number(number @ (NumberSetting::TriggerPercent | NumberSetting::KeptMessages)) => {
                return sentence_case(&number.range().to_string()).into();
            }
            Row::Number(number @ NumberSetting::MaxConsecutiveReplies) => {
                return format!(
                    "Replies in a row before a group waits for you, {}",
                    number.range()
                )
                .into();
            }
            Row::SummaryApiUrl => "Empty uses the main API URL",
            Row::Prompt(PromptKind::Conversation) => "",
            Row::Prompt(PromptKind::SpeakerNudge) => {
                "Sent before each group reply; empty sends none"
            }
            Row::Passkey => "Encrypts your sessions, Library and backups",
            Row::RememberedDevice => "Unlocks here without asking for the passkey",
            Row::OsSignIn => OS_SIGN_IN_DESCRIPTION,
            Row::BackUpNow | Row::BackupPoints => "",
            Row::Verify => "Makes sure every backup file is intact",
            Row::RebuildIndex => "Use this when backup points are missing from the list",
            Row::ReplaceDatabase => "Loads a copy made with Export database, after taking a backup",
            Row::ExportDatabase => "Saves a copy that is not encrypted",
            Row::BackupsEnabled => "On closing, and every hour while the app runs",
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
                "Once the changes are this large, against the last full backup"
            }
            Row::Number(NumberSetting::RebaseHardCeiling) => {
                "A full backup is taken after this many"
            }
            Row::Version => "",
            Row::UpdateChannel => "Which releases update checks look at",
        };
        text.into()
    }

    /// What a search matches besides the title and the group's heading.
    fn keywords(self) -> &'static str {
        match self {
            Row::RememberedDevice => "Forget this device",
            Row::BackupPoints => "restore",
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

    /// Whether the action of this row reads the setting called `field`, so that a refused value
    /// of it keeps the action from starting.
    pub(super) fn reads(self, field: &str) -> bool {
        match self {
            Row::TestConnection => {
                field.starts_with("auth.") || matches!(field, "api_url" | "tls_skip_verify")
            }
            Row::BackUpNow => field.starts_with("backup."),
            _ => false,
        }
    }

    fn matches(self, lowercase_query: &str) -> bool {
        [
            self.title(),
            self.heading().unwrap_or_default(),
            self.keywords(),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(lowercase_query))
    }
}

/// What decides which of the conditional rows exist.
#[derive(Clone, Copy, Debug)]
pub(super) struct Conditions {
    pub(super) auth: AuthKind,
    /// Whether the directory has a passkey.
    pub(super) encrypted: bool,
    pub(super) device_remembered: bool,
    /// Whether the backup index cannot open, which leaves no point to list.
    pub(super) index_unavailable: bool,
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
            [
                Row::ApiUrl,
                Row::TlsSkipVerify,
                Row::TestConnection,
                Row::Authentication,
            ]
            .into_iter()
            .chain(fields)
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
        Section::DataSecurity => conditions
            .encrypted
            .then_some(Row::Passkey)
            .into_iter()
            .chain(
                conditions
                    .device_remembered
                    .then_some([Row::RememberedDevice, Row::OsSignIn])
                    .into_iter()
                    .flatten(),
            )
            .chain([
                Row::BackupsEnabled,
                Row::BackUpNow,
                Row::Verify,
                Row::RebuildIndex,
                Row::ReplaceDatabase,
                Row::ExportDatabase,
                Row::Number(NumberSetting::KeepAllDays),
                Row::Number(NumberSetting::KeepDailyDays),
                Row::Number(NumberSetting::KeepWeeklyDays),
                Row::Number(NumberSetting::RebaseThresholdPercent),
                Row::Number(NumberSetting::RebaseHardCeiling),
            ])
            // Last, so that a list that grows moves no row.
            .chain((!conditions.index_unavailable).then_some(Row::BackupPoints))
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
        encrypted: false,
        device_remembered: false,
        index_unavailable: false,
    };

    #[test]
    fn a_description_names_the_values_its_number_accepts() {
        for (number, expected) in [
            (NumberSetting::TriggerPercent, "1 to 100"),
            (NumberSetting::KeptMessages, "At least 1"),
            (
                NumberSetting::MaxConsecutiveReplies,
                "Replies in a row before a group waits for you, 1 to 50",
            ),
        ] {
            let description = Row::Number(number).description(SendKey::Enter);
            assert_eq!(description.as_ref(), expected);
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
                Row::TlsSkipVerify,
                Row::TestConnection,
                Row::Authentication,
                Row::AuthField(Field::BasicUsername),
                Row::AuthField(Field::BasicPassword),
            ]
        );
    }

    #[test]
    fn the_encryption_rows_exist_only_for_what_the_directory_has() {
        let encrypted = Conditions {
            encrypted: true,
            ..NOTHING
        };
        let remembered = Conditions {
            device_remembered: true,
            ..encrypted
        };

        assert_eq!(
            section_rows(Section::DataSecurity, NOTHING)[0],
            Row::BackupsEnabled
        );
        assert_eq!(
            section_rows(Section::DataSecurity, encrypted)[..2],
            [Row::Passkey, Row::BackupsEnabled]
        );
        assert_eq!(
            section_rows(Section::DataSecurity, remembered)[..4],
            [
                Row::Passkey,
                Row::RememberedDevice,
                Row::OsSignIn,
                Row::BackupsEnabled
            ]
        );
    }

    #[test]
    fn data_and_security_ends_with_retention_and_then_the_backup_points() {
        let rows = section_rows(Section::DataSecurity, NOTHING);

        let titles: Vec<_> = rows.iter().map(|row| row.title()).collect();
        assert_eq!(
            titles,
            [
                "Automatic backups",
                "Back up now",
                "Check backups",
                "Rebuild index",
                "Replace database",
                "Export database",
                "Keep all (days)",
                "Keep daily (days)",
                "Keep weekly (days)",
                "New full backup at (%)",
                "Changes between full backups",
                "Backup points",
            ]
        );
    }

    #[test]
    fn a_section_names_its_groups_only_when_it_has_more_than_one() {
        let everything = Conditions {
            auth: AuthKind::Basic,
            encrypted: true,
            device_remembered: true,
            index_unavailable: false,
        };

        for section in Section::ALL {
            let rows = section_rows(section, everything);
            let headings: Vec<_> = rows
                .chunk_by(|a, b| a.heading() == b.heading())
                .map(|group| group[0].heading())
                .collect();
            match headings[..] {
                [only] => assert_eq!(only, None, "{section:?}"),
                _ => assert!(headings.iter().all(Option::is_some), "{section:?}"),
            }
        }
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
            .map(Some)
        );
        let server_template: Vec<_> = rows[3..5].iter().map(|row| row.title()).collect();
        assert_eq!(
            server_template,
            [
                "When the server's template matches another preset",
                "Dismissed template suggestions"
            ]
        );
        let titles: Vec<_> = rows[5..].iter().map(|row| row.title()).collect();
        assert_eq!(
            titles,
            [
                "Allow attachments",
                "Per-file limit (KB)",
                "Per-message limit (KB)",
                "File summary prompt",
                "Context size",
                "Condense long conversations",
                "Condense at % of context",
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
    fn a_search_matches_group_headings_and_restore() {
        let encrypted = Conditions {
            encrypted: true,
            ..NOTHING
        };
        let found = |query| {
            let matches = matching_rows(query, encrypted);
            matches
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .collect::<Vec<_>>()
        };

        assert_eq!(found("encrypt"), [Row::Passkey]);
        assert_eq!(found("restore"), [Row::BackupPoints]);
        let backup = found("backup");
        assert!(backup.contains(&Row::BackUpNow), "{backup:?}");
        assert!(backup.contains(&Row::Verify), "{backup:?}");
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
