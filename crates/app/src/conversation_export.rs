//! Exporting a Session's Branch path to a file (ADR-0020): the formats, and the one entry point
//! that walks the path, applies the export-scope Regex rules, resolves the metadata and renders.

use std::collections::HashMap;

use adamantine_core::config::Config;
use adamantine_core::context::condensed_count;
use adamantine_core::export::{
    ExportAttachment, ExportDescription, ExportMessage, ExportMeta, FILE_ROW_SPEAKER, render_html,
    render_jsonl, render_markdown,
};
use adamantine_core::files::{
    FoldedRow, fold_file_snapshots, is_snapshot, snapshot_basename, snapshot_inner_text,
};
use adamantine_core::regex_rules::{self as rules, CompiledRule, Scope};
use adamantine_core::session::{Message, NodeId, Role, Session, now_iso8601};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;
use uuid::Uuid;

use crate::export_file::{ExportFile, WriteMode, export_file_name};
use crate::message_header::MessageAuthors;
use crate::presets::PresetLibrary;
use crate::prompt::global_worldbook_ids;
use crate::regex_rules;
use crate::sessions::load_active_persona;
use crate::sessions_store::{SessionStoreError, open_session};
use crate::worldbooks::applying_ids;

/// The stem of the suggested file name of a Session whose title leaves none.
const FALLBACK_STEM: &str = "Conversation";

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
/// Each message is then named and has its `{{char}}` and `{{user}}` filled exactly as the chat
/// view names and fills it ([`MessageAuthors`]), so a Session without a Character card keeps its
/// placeholders raw. The metadata names the live Character, the Persona and the World books that
/// apply to the Session (the configuration's global ones, then its own), each by its current
/// name; a group chat names its whole cast in cast order instead of one Character. A deleted
/// Character, a Persona that no longer exists and a World book that no longer exists are left
/// out. Each message the chat view draws faint under its "Not sent to the model" divider is
/// marked condensed ([`condensed_rows`]), even when the range ends above the last Summary. A
/// reply with no recorded speaker in a group is the cast member at position 0. It names the
/// instruct preset `config` chooses as the Template, and the reasoning preset it chooses splits
/// the thinking. The Model is the Session's own, else `loaded_model`, which the caller passes
/// only for the open Session, else none.
///
/// Errors with [`ConversationExportError::EmptyBranchPath`] when the range holds no message,
/// `MessageNotFound` for an `end` the Session does not have, and a session store or database
/// error when the Session, its rules, its names or the presets cannot be read: a failed read is
/// never taken for a reference that does not resolve.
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
    let authors = MessageAuthors::of(&session, db)?;
    let condensed = condensed_rows(&session, end, &path);
    let mut messages: Vec<ExportMessage> = fold_file_snapshots(path, attached_file, is_user)
        .into_iter()
        .map(|row| exported(row, &compiled, &authors))
        .collect();
    for message in messages.iter_mut().take(condensed) {
        message.condensed = true;
    }
    let persona = load_active_persona(&session, Some(db))?;
    let worldbooks = worldbook_names(db, config, &session)?;
    let presets = PresetLibrary::load(db)?;
    let model = [session.model.as_deref(), loaded_model]
        .into_iter()
        .flatten()
        .find(|model| !model.is_empty());
    let cast = authors.live_cast_names();
    let exported_at = now_iso8601();
    let description = ExportDescription {
        meta: ExportMeta {
            character: authors.live_character_name(),
            cast: &cast,
            persona: persona.as_ref().map(|persona| persona.name.as_str()),
            model,
            template: Some(&presets.instruct(config).preset.name),
            worldbooks: &worldbooks,
            exported_at: &exported_at,
        },
        messages: &messages,
        reasoning: Some(&presets.reasoning(config).preset),
    };
    let rendered = match format {
        ExportFormat::Html => render_html(&description),
        ExportFormat::Markdown => render_markdown(&description),
        ExportFormat::Jsonl => render_jsonl(&description),
    };
    Ok(ExportFile {
        file_name: export_file_name(&title, FALLBACK_STEM, format.extension()),
        name: title,
        contents: rendered.into_bytes(),
        mode: WriteMode::OwnerOnly,
    })
}

/// How many of the first rows of the exported range, `range` ending at `end`, the chat view
/// draws as not sent to the model: the rows above the last Summary of the stored head path, which
/// the chat shows and whose messages are the only ones its message menu offers to end a range at.
/// A range ending off that path, which the chat cannot offer, is counted over itself instead.
fn condensed_rows(session: &Session, end: RangeEnd, range: &[&Message]) -> usize {
    let shown = match end {
        RangeEnd::Message(node) if !session.tree.current_branch_ids().contains(&node) => {
            range.to_vec()
        }
        RangeEnd::Head | RangeEnd::Message(_) => session.tree.branch_path(),
    };
    let rows = fold_file_snapshots(shown, attached_file, is_user);
    condensed_count(rows.iter().map(|row| row.item.role))
}

fn is_user(message: &&Message) -> bool {
    message.role == Role::User
}

/// The file `message` is the snapshot of, as an export lists it, or `None` for any other message.
fn attached_file(message: &&Message) -> Option<ExportAttachment> {
    if message.role != Role::System || !is_snapshot(&message.content) {
        return None;
    }
    Some(ExportAttachment {
        name: snapshot_basename(&message.content)?,
        size: snapshot_inner_text(&message.content).len() as u64,
        stored: message.content.clone(),
        timestamp: message.timestamp.clone(),
    })
}

/// `row` as exported: its message rewritten by the export-scope rules in `compiled`, then
/// labelled and filled with the names `authors` gives it, as the chat view shows it. A "File" row
/// has no text, and its file snapshots are neither rewritten nor filled.
fn exported(
    row: FoldedRow<&Message, ExportAttachment>,
    compiled: &[CompiledRule],
    authors: &MessageAuthors,
) -> ExportMessage {
    let FoldedRow {
        item: message,
        files: attachments,
        file_row,
    } = row;
    if file_row {
        return ExportMessage {
            role: Role::System,
            speaker: FILE_ROW_SPEAKER.to_owned(),
            content: String::new(),
            timestamp: message.timestamp.clone(),
            thought_seconds: None,
            attachments,
            condensed: false,
        };
    }
    let ruled = rules::apply(compiled, Scope::Export, message.role, &message.content);
    let content = match authors.role_names(message.role, message.speaker.as_ref()) {
        Some(names) => names.fill(&ruled),
        None => ruled.into_owned(),
    };
    ExportMessage {
        role: message.role,
        speaker: authors
            .author(message.role, message.speaker.as_ref())
            .name
            .to_owned(),
        content,
        timestamp: message.timestamp.clone(),
        thought_seconds: message.thought_seconds,
        attachments,
        condensed: false,
    }
}

/// The current names of the World books that apply to `session`, in the order the chat scans
/// them, leaving out each UUID no stored book has. Errors when the books or a 3.x name in the
/// configuration's list cannot be read.
fn worldbook_names(
    db: &Database,
    config: &Config,
    session: &Session,
) -> Result<Vec<String>, DbError> {
    let applying = applying_ids(
        &global_worldbook_ids(&config.worldbooks, db)?,
        &session.worldbooks,
    );
    let mut stored: HashMap<Uuid, String> = db
        .list_worldbooks()?
        .into_iter()
        .map(|book| (book.id, book.name))
        .collect();
    Ok(applying
        .into_iter()
        .filter_map(|id| stored.remove(&id))
        .collect())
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
