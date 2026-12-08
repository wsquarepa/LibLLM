//! Exporting a Session's Branch path to a file (ADR-0020): the formats, and the one entry point
//! that walks the path, applies the export-scope Regex rules, resolves the metadata and renders.

use adamantine_core::config::Config;
use adamantine_core::export::{ExportMeta, render_html, render_jsonl, render_markdown};
use adamantine_core::regex_rules::{self as rules, Scope};
use adamantine_core::session::{Message, NodeId, Session, now_iso8601};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;

use crate::export_file::{ExportFile, WriteMode, export_file_name};
use crate::presets::PresetLibrary;
use crate::regex_rules;
use crate::sessions_store::{SessionStoreError, open_session};

/// The stem of the suggested file name of a Session whose title leaves none.
const FALLBACK_STEM: &str = "Conversation";

/// What a speaker label falls back to while names are not resolved.
const ASSISTANT_LABEL: &str = "Assistant";
const USER_LABEL: &str = "User";

/// A format a conversation is exported in. The menu item the user picks is the format, so no
/// name is ever parsed into one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Html,
    Markdown,
    Jsonl,
}

impl ExportFormat {
    /// Every format, in the order a menu lists them.
    pub const ALL: [Self; 3] = [Self::Html, Self::Markdown, Self::Jsonl];

    pub fn label(self) -> &'static str {
        match self {
            Self::Html => "HTML",
            Self::Markdown => "Markdown",
            Self::Jsonl => "JSONL",
        }
    }

    /// The file extension, without its dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
            Self::Jsonl => "jsonl",
        }
    }
}

/// The message that ends the exported range, which starts at the Session's first message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeEnd {
    /// The stored head: the whole Branch path the chat shows.
    Head,
    /// A chosen message, and every message above it on its path.
    Message(NodeId),
}

/// Why [`export_conversation`] rendered nothing.
#[derive(Debug, Error)]
pub enum ConversationExportError {
    #[error("session {id} has no message to export")]
    EmptyBranchPath { id: String },
    #[error("message {node_id} does not exist in session {session_id}")]
    MessageNotFound { session_id: String, node_id: NodeId },
    #[error(transparent)]
    Session(#[from] SessionStoreError),
    #[error("the export could not be read from the database")]
    Storage(#[from] DbError),
}

/// Renders the stored Session `session_id` from its first message to `end` in `format`, as an
/// owner-only file suggested under the Session's title.
///
/// Export-scope Regex rules rewrite each message their targets name, file snapshots excepted.
/// The metadata names the instruct preset `config` chooses as the Template, and the reasoning
/// preset it chooses splits the thinking. The Model is the Session's own, else `loaded_model`,
/// which the caller passes only for the open Session, else none.
///
/// Errors with [`ConversationExportError::EmptyBranchPath`] when the range holds no message,
/// `MessageNotFound` for an `end` the Session does not have, and a session store or database
/// error when the Session, its rules or the presets cannot be read.
pub fn export_conversation(
    db: &Database,
    config: &Config,
    session_id: &str,
    end: RangeEnd,
    format: ExportFormat,
    loaded_model: Option<&str>,
) -> Result<ExportFile, ConversationExportError> {
    let _span =
        tracing::info_span!("export.conversation", session_id, format = format.label()).entered();
    let session = open_session(db, session_id)?;
    let title = db.session_name(session_id)?;
    let path = range(&session, session_id, end)?;
    let compiled = regex_rules::compile(&regex_rules::rules(db)?);
    let messages: Vec<Message> = path
        .into_iter()
        .map(|message| Message {
            content: rules::apply(&compiled, Scope::Export, message.role, &message.content)
                .into_owned(),
            ..message.clone()
        })
        .collect();
    let messages: Vec<&Message> = messages.iter().collect();
    let presets = PresetLibrary::load(db)?;
    let reasoning = &presets.reasoning(config).preset;
    let model = [session.model.as_deref(), loaded_model]
        .into_iter()
        .flatten()
        .find(|model| !model.is_empty());
    let exported_at = now_iso8601();
    let meta = ExportMeta {
        character: None,
        persona: None,
        model,
        template: Some(&presets.instruct(config).preset.name),
        worldbooks: &[],
        exported_at: &exported_at,
    };
    let rendered = match format {
        ExportFormat::Html => render_html(&messages, &meta, Some(reasoning)),
        ExportFormat::Markdown => render_markdown(&messages, &meta, Some(reasoning)),
        ExportFormat::Jsonl => render_jsonl(&messages, ASSISTANT_LABEL, USER_LABEL),
    };
    Ok(ExportFile {
        file_name: export_file_name(&title, FALLBACK_STEM, format.extension()),
        name: title,
        contents: rendered.into_bytes(),
        mode: WriteMode::OwnerOnly,
    })
}

/// The messages from the Session's first to `end`, in order.
fn range<'a>(
    session: &'a Session,
    session_id: &str,
    end: RangeEnd,
) -> Result<Vec<&'a Message>, ConversationExportError> {
    let last = match end {
        RangeEnd::Head => session.tree.head(),
        RangeEnd::Message(node_id) => Some(node_id),
    }
    .ok_or_else(|| ConversationExportError::EmptyBranchPath {
        id: session_id.to_owned(),
    })?;
    let mut path = Vec::new();
    let mut current = Some(last);
    while let Some(node_id) = current {
        let node =
            session
                .tree
                .node(node_id)
                .ok_or_else(|| ConversationExportError::MessageNotFound {
                    session_id: session_id.to_owned(),
                    node_id,
                })?;
        path.push(&node.message);
        current = node.parent;
    }
    path.reverse();
    Ok(path)
}
