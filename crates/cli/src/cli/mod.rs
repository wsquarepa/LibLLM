//! Command-line argument parsing and CLI override definitions.

pub mod db;
pub mod preset;
pub mod search;

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use adamantine_app::settings::ConnectionFlags;
use adamantine_core::config::CliOverrides;
use adamantine_core::preset::PresetKind;
use adamantine_core::sampling::SamplingOverrides;
use adamantine_storage::ObjectKind;
use anyhow::{Context, anyhow};
use clap::{Parser, Subcommand};

/// Client-side wrapper around `adamantine_core::config::AuthKind` for clap's `ValueEnum` parsing.
/// Keeps CLI-framework concerns out of the `adamantine-cli` crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[clap(rename_all = "lowercase")]
pub enum AuthKindArg {
    None,
    Basic,
    Bearer,
    Header,
    Query,
}

impl From<AuthKindArg> for adamantine_core::config::AuthKind {
    fn from(arg: AuthKindArg) -> Self {
        match arg {
            AuthKindArg::None => adamantine_core::config::AuthKind::None,
            AuthKindArg::Basic => adamantine_core::config::AuthKind::Basic,
            AuthKindArg::Bearer => adamantine_core::config::AuthKind::Bearer,
            AuthKindArg::Header => adamantine_core::config::AuthKind::Header,
            AuthKindArg::Query => adamantine_core::config::AuthKind::Query,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum ChatModeArg {
    #[value(name = "action-value")]
    ActionValue,
    #[value(name = "round-robin")]
    RoundRobin,
    #[value(name = "weighted-random")]
    WeightedRandom,
    #[value(name = "directed")]
    Directed,
}

impl From<ChatModeArg> for adamantine_core::group_chat::ChatMode {
    fn from(v: ChatModeArg) -> Self {
        match v {
            ChatModeArg::ActionValue => Self::ActionValue,
            ChatModeArg::RoundRobin => Self::RoundRobin,
            ChatModeArg::WeightedRandom => Self::WeightedRandom,
            ChatModeArg::Directed => Self::Directed,
        }
    }
}

const ARCHIVED_PASSKEY_HELP: &str = "Passkey the backup was made with, when it is an earlier one";

#[derive(Subcommand)]
pub enum RecoverCommand {
    /// List all backup points
    List,
    /// Check every backup file for damage
    Verify {
        /// Also rebuild the database of every backup, which is slower
        #[arg(long)]
        full: bool,
        #[arg(
            long = "archived-passkey",
            env = "ADAMANTINE_ARCHIVED_PASSKEY",
            hide_env_values = true,
            help = ARCHIVED_PASSKEY_HELP
        )]
        archived_passkey: Option<String>,
    },
    /// Replace the database with the data of a backup point
    Restore {
        /// ID of the backup point, as `recover list` prints it
        id: String,
        /// Skip confirmation prompt
        #[arg(long, short = 'y')]
        yes: bool,
        /// Restore even a backup older than some of your data, and lose that data
        #[arg(long, alias = "discard-presets")]
        discard_newer_data: bool,
        #[arg(
            long = "archived-passkey",
            env = "ADAMANTINE_ARCHIVED_PASSKEY",
            hide_env_values = true,
            help = ARCHIVED_PASSKEY_HELP
        )]
        archived_passkey: Option<String>,
    },
    /// Rebuild the backup index from the backup files
    RebuildIndex,
}

#[derive(Subcommand)]
pub enum DbSubcommand {
    /// Execute a single SQL statement
    Sql {
        /// Allow mutating statements (INSERT/UPDATE/DELETE/etc.)
        #[arg(long)]
        write: bool,
        /// Output format
        #[arg(long, default_value = "table")]
        format: String,
        /// SQL statement to execute, with or without its final `;`
        query: String,
    },
    /// Open an interactive SQL REPL
    Shell {
        /// Allow mutating statements within the session
        #[arg(long)]
        write: bool,
        /// Keep no history on disk for this session. An encrypted data directory never has any
        #[arg(long)]
        private: bool,
    },
    /// Write a fully decrypted SQLite database to the given path
    Dump {
        /// Skip overwrite confirmation if the output path already exists
        #[arg(long, short = 'y')]
        yes: bool,
        /// Output path
        path: std::path::PathBuf,
    },
    /// Replace the encrypted database with the contents of a plaintext SQLite file at the given path
    Import {
        /// Skip the confirmation prompt
        #[arg(long, short = 'y')]
        yes: bool,
        /// Plaintext SQLite file
        path: std::path::PathBuf,
    },
}

/// The kinds of preset `admc preset` manages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum PresetKindArg {
    Sampling,
    Instruct,
    Context,
    Reasoning,
}

impl PresetKindArg {
    /// The kind, when it is a global one (ADR-0029).
    pub fn global(self) -> Option<PresetKind> {
        match self {
            Self::Sampling => None,
            Self::Instruct => Some(PresetKind::Instruct),
            Self::Context => Some(PresetKind::Context),
            Self::Reasoning => Some(PresetKind::Reasoning),
        }
    }

    /// The kind as storage names it.
    pub fn object(self) -> ObjectKind {
        self.global()
            .map_or(ObjectKind::SamplingPreset, ObjectKind::Preset)
    }
}

impl From<PresetKind> for PresetKindArg {
    fn from(kind: PresetKind) -> Self {
        match kind {
            PresetKind::Instruct => Self::Instruct,
            PresetKind::Context => Self::Context,
            PresetKind::Reasoning => Self::Reasoning,
        }
    }
}

/// The kind in lower case, as a sentence names it.
impl fmt::Display for PresetKindArg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.global() {
            Some(kind) => kind.fmt(f),
            None => f.write_str("sampling"),
        }
    }
}

/// Every command names its kind with `--kind` and its preset by its exact name, including case.
#[derive(Subcommand)]
pub enum PresetCommand {
    /// Forget every dismissed server template suggestion, so the desktop app offers them again
    ForgetDismissals,
    /// List the presets of a kind
    List {
        #[arg(long)]
        kind: PresetKindArg,
    },
    /// Print a preset as JSON
    Show {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
    },
    /// Write a preset to a file as SillyTavern-compatible JSON
    Export {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
        /// The file to write, replacing any file there
        path: std::path::PathBuf,
    },
    /// Store the preset a JSON file holds as a new preset of the kind, failing when a preset of
    /// the kind already has its name
    Import {
        #[arg(long)]
        kind: PresetKindArg,
        path: std::path::PathBuf,
    },
    /// Rename a preset
    Rename {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
        new_name: String,
    },
    /// Store a copy of a preset under a new name
    Duplicate {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
    },
    /// Delete a preset
    Delete {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
    },
    /// Reset an edited built-in preset to its bundled copy, or with --deleted store every deleted
    /// built-in again at its original identity (instruct, context and reasoning only)
    Restore {
        #[arg(long)]
        kind: PresetKindArg,
        /// The built-in's current name
        #[arg(required_unless_present = "deleted")]
        name: Option<String>,
        /// Restore the built-ins that were deleted, instead of one that was edited
        #[arg(long, conflicts_with = "name")]
        deleted: bool,
    },
    /// Edit a preset's JSON in $EDITOR
    Edit {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
    },
    /// Make a preset the Settings default of its kind (instruct, context or reasoning)
    Default {
        #[arg(long)]
        kind: PresetKindArg,
        name: String,
    },
}

#[derive(Subcommand)]
pub enum Command {
    /// Edit a character card or world book in $EDITOR
    Edit {
        /// Type of content to edit: "character" or "worldbook"
        kind: String,
        /// Name of the character or world book
        name: String,
    },
    /// Import characters, world books, personas, system prompts, presets, or macros from files
    Import {
        /// File(s) to import (.json, .png, or .txt)
        files: Vec<std::path::PathBuf>,
        /// Force content type: character, char, worldbook, wb, book, persona, prompt, system-prompt,
        /// instruct, context, reasoning, sampling, macro
        #[arg(long = "type", short = 't')]
        kind: Option<String>,
    },
    /// Manage database backups (list, verify, restore, rebuild-index).
    /// Without a subcommand, opens an interactive menu on a TTY or prints
    /// this help in non-interactive environments.
    Recover {
        #[command(subcommand)]
        command: Option<RecoverCommand>,
    },
    /// Update Adamantine Chat to the latest build. Without a branch, opens a
    /// branch picker on a TTY or updates to stable non-interactively.
    Update {
        /// Target branch name (omit for stable / interactive picker)
        branch: Option<String>,
        /// Skip downgrade confirmation
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Search every stored message.
    Search {
        /// Words, "a phrase", role:, before:, after: and session: filters, or m: and a raw FTS5 query
        query: String,
        /// Maximum number of results to print
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Emit a JSON array instead of human-readable text
        #[arg(long)]
        json: bool,
        /// Print full message content (with match highlighting) instead of a snippet
        #[arg(long)]
        full: bool,
    },
    /// Manage presets.
    Preset {
        #[command(subcommand)]
        command: PresetCommand,
    },
    /// Direct database inspection and editing.
    #[command(alias = "database")]
    Db {
        #[command(subcommand)]
        command: DbSubcommand,
    },
}

/// Parses a `"name=value,name=value"` talkativeness override string into a map keyed by
/// member name.
///
/// Each entry must be `name=f32`; the values are kept as written, `NaN` and `inf` included, for
/// the group's cast validation to check and clamp. An empty string returns an empty map.
/// Malformed entries (missing `=`, empty name, empty value, or non-numeric value) return an
/// error.
pub fn parse_talkativeness(raw: &str) -> anyhow::Result<HashMap<String, f32>> {
    let mut out = HashMap::new();
    if raw.trim().is_empty() {
        return Ok(out);
    }
    for piece in raw.split(',') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let (name, value) = piece
            .split_once('=')
            .ok_or_else(|| anyhow!("invalid --talkativeness entry: {piece}"))?;
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            return Err(anyhow!(
                "--talkativeness entry has no character name: {piece}"
            ));
        }
        if value.is_empty() {
            return Err(anyhow!("--talkativeness entry has empty value: {piece}"));
        }
        let parsed: f32 = value
            .parse()
            .with_context(|| format!("invalid talkativeness value: {value}"))?;
        out.insert(name.to_owned(), parsed);
    }
    Ok(out)
}

#[derive(Parser)]
#[command(
    name = "admc",
    about = "CLI chat client for llama.cpp completions API",
    disable_version_flag = true
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Print version and exit
    #[arg(short = 'V', long, action = clap::ArgAction::SetTrue)]
    pub version: bool,

    /// Data directory, created when there is none at this path
    #[arg(short = 'd', long)]
    pub data: Option<PathBuf>,

    /// Continue a previous session by UUID (use with -m and -d)
    #[arg(long = "continue", requires = "data", requires = "message")]
    pub continue_session: Option<String>,

    /// Passkey of the data directory (requires -d)
    #[arg(long, env = "ADAMANTINE_PASSKEY", hide_env_values = true)]
    pub passkey: Option<String>,

    /// Use or create a data directory without encryption (requires -d)
    #[arg(long, requires = "data")]
    pub no_encrypt: bool,

    /// Send a single message and exit (use "-" to read from stdin)
    #[arg(short = 'm', long)]
    pub message: Option<String>,

    /// System prompt for this run (overrides all other system prompt sources)
    #[arg(short = 'r', long)]
    pub system_prompt: Option<String>,

    /// Persona to use
    #[arg(short = 'p', long)]
    pub persona: Option<String>,

    /// Author's note for this run (blank text clears the session note for this run)
    #[arg(long)]
    pub note: Option<String>,

    /// Messages that follow the author's note, counted from the end; 0 puts it at the top
    /// (requires --note)
    #[arg(long, requires = "note")]
    pub note_depth: Option<u32>,

    /// Put the author's note just below the system prompt (requires --note)
    #[arg(long, requires = "note")]
    pub note_top: bool,

    /// API base URL (without /completions suffix)
    #[arg(long, env = "ADAMANTINE_API_URL")]
    pub api_url: Option<String>,

    /// Instruct preset name, matched exactly, including case (e.g. "Mistral V3-Tekken", "ChatML", "Raw")
    #[arg(short = 't', long)]
    pub template: Option<String>,

    /// Sampling temperature
    #[arg(long)]
    pub temperature: Option<f64>,

    /// Top-K sampling
    #[arg(long)]
    pub top_k: Option<i64>,

    /// Top-P (nucleus) sampling
    #[arg(long)]
    pub top_p: Option<f64>,

    /// Min-P sampling
    #[arg(long)]
    pub min_p: Option<f64>,

    /// How many of the last tokens the repeat penalty looks at
    #[arg(long)]
    pub repeat_last_n: Option<i64>,

    /// Repeat penalty strength
    #[arg(long)]
    pub repeat_penalty: Option<f64>,

    /// Maximum tokens to generate (-1 for unlimited)
    #[arg(long)]
    pub max_tokens: Option<i64>,

    /// Character cards to use (repeatable for group chats; requires -p)
    #[arg(short = 'c', long, requires = "persona", num_args = 1)]
    pub character: Vec<String>,

    /// Speaker mode of a group chat: how the next speaker is picked
    #[arg(long, value_enum, default_value_t = ChatModeArg::ActionValue)]
    pub chat_mode: ChatModeArg,

    /// Per-character talkativeness override (e.g. "alice=0.7,bob=0.3")
    #[arg(long)]
    pub talkativeness: Option<String>,

    /// Make this cast member give the reply, by name: a forced turn in a group chat
    #[arg(long, value_name = "NAME", requires = "message")]
    pub speaker: Option<String>,

    /// Scenario of a new session; a group's is set only when it is created
    #[arg(long, value_name = "TEXT")]
    pub scenario: Option<String>,

    /// Skip TLS certificate verification for API connections
    #[arg(long)]
    pub tls_skip_verify: bool,

    /// Do not condense the conversation for this run, even when condensing is on
    #[arg(long)]
    pub no_summarize: bool,

    /// Authentication type for API requests
    #[arg(long, value_enum)]
    pub auth_type: Option<AuthKindArg>,

    /// Username for Basic auth
    #[arg(long)]
    pub auth_basic_username: Option<String>,

    /// Header name for Header auth
    #[arg(long)]
    pub auth_header_name: Option<String>,

    /// Query parameter name for Query auth
    #[arg(long)]
    pub auth_query_name: Option<String>,

    /// Write debug log to this path instead of a temp file
    #[arg(long)]
    pub debug: Option<PathBuf>,

    /// What the debug log records (e.g. "info,adamantine_storage::db=debug"). Requires --debug.
    #[arg(long, requires = "debug")]
    pub log_filter: Option<String>,

    /// Write a timings report to ./timings.log or an optional custom path
    #[arg(long, num_args = 0..=1, default_missing_value = "./timings.log")]
    pub timings: Option<PathBuf>,

    /// Remove Adamantine Chat temporary debug logs and exit
    #[arg(long)]
    pub cleanup: bool,

    /// Internal: trigger Destroy All Data flow non-interactively. Used only by tests.
    #[cfg(debug_assertions)]
    #[arg(long, hide = true)]
    pub debug_trigger_destroy_all: bool,
}

impl Args {
    pub fn sampling_overrides(&self) -> SamplingOverrides {
        SamplingOverrides {
            temperature: self.temperature,
            top_k: self.top_k,
            top_p: self.top_p,
            min_p: self.min_p,
            repeat_last_n: self.repeat_last_n,
            repeat_penalty: self.repeat_penalty,
            max_tokens: self.max_tokens,
        }
    }

    pub fn connection_flags(&self) -> ConnectionFlags {
        ConnectionFlags {
            api_url: self.api_url.clone(),
            tls_skip_verify: self.tls_skip_verify,
            auth_type: self.auth_type.map(Into::into),
            auth_basic_username: self.auth_basic_username.clone(),
            auth_header_name: self.auth_header_name.clone(),
            auth_query_name: self.auth_query_name.clone(),
        }
    }

    pub fn cli_overrides(&self) -> CliOverrides {
        CliOverrides {
            template: self.template.clone(),
            sampling: self.sampling_overrides(),
            system_prompt: self.system_prompt.clone(),
            persona: self.persona.clone(),
            characters: self.character.clone(),
            chat_mode: if !self.character.is_empty() {
                Some(self.chat_mode.into())
            } else {
                None
            },
            scenario: self.scenario.clone(),
            talkativeness: HashMap::new(),
            author_note: self.note.clone(),
            author_note_depth: self.note_depth,
            author_note_at_top: self.note_top.then_some(true),
            no_summarize: self.no_summarize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parse_talkativeness_overrides_simple() {
        let m = parse_talkativeness("alice=0.3,bob=0.8").unwrap();
        assert_eq!(m.get("alice"), Some(&0.3));
        assert_eq!(m.get("bob"), Some(&0.8));
    }

    #[test]
    fn parse_talkativeness_keeps_values_for_the_cast_validation_to_check() {
        let m = parse_talkativeness("alice=2.0,bob=-1.0,carol=inf").unwrap();
        assert_eq!(m.get("alice"), Some(&2.0));
        assert_eq!(m.get("bob"), Some(&-1.0));
        assert_eq!(m.get("carol"), Some(&f32::INFINITY));
    }

    #[test]
    fn parse_talkativeness_rejects_malformed() {
        assert!(parse_talkativeness("alice").is_err());
        assert!(parse_talkativeness("alice=").is_err());
        assert!(parse_talkativeness("=0.5").is_err());
        assert!(parse_talkativeness("alice=abc").is_err());
    }

    #[test]
    fn parse_talkativeness_empty_returns_empty_map() {
        let m = parse_talkativeness("").unwrap();
        assert!(m.is_empty());
    }

    #[test]
    fn multiple_characters_parse_in_order() {
        let args = Args::try_parse_from([
            "admc", "-c", "alice", "-c", "bob", "-c", "charlie", "-p", "me",
        ])
        .unwrap();
        assert_eq!(args.character, vec!["alice", "bob", "charlie"]);
    }

    #[test]
    fn group_without_persona_is_rejected() {
        let result = Args::try_parse_from(["admc", "-c", "alice", "-c", "bob"]);
        assert!(result.is_err());
    }

    #[test]
    fn chat_mode_default_action_value() {
        let args = Args::try_parse_from(["admc", "-c", "alice", "-c", "bob", "-p", "me"]).unwrap();
        assert!(matches!(args.chat_mode, ChatModeArg::ActionValue));
    }

    #[test]
    fn chat_mode_weighted_random_parses() {
        let args = Args::try_parse_from([
            "admc",
            "-c",
            "alice",
            "-c",
            "bob",
            "-p",
            "me",
            "--chat-mode",
            "weighted-random",
        ])
        .unwrap();
        assert!(matches!(args.chat_mode, ChatModeArg::WeightedRandom));
    }

    #[test]
    fn chat_mode_directed_parses() {
        let args = Args::try_parse_from([
            "admc",
            "-c",
            "alice",
            "-c",
            "bob",
            "-p",
            "me",
            "--chat-mode",
            "directed",
        ])
        .unwrap();
        assert!(matches!(args.chat_mode, ChatModeArg::Directed));
    }
}
