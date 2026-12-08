//! The chat pane: the open session's messages, the reply as it streams in, and the composer with
//! the session's chips in its footer and the next prompt's token count under it.
//!
//! The view owns what it shows and talks to the application crate's chat operations itself. It
//! reports [`ChatViewEvent::Settled`] when a generation has ended so the owner can reload the
//! stored session and hand it back through [`ChatView::show`].

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use adamantine_app::attachments::Attachment;
use adamantine_app::branches;
use adamantine_app::chat::turn_chain::{
    self, Chain, ChainEnd, ChainEvent, ChainStart, Regeneration, UserMessage, start_chain,
};
use adamantine_app::chat::{
    self, ChatConnection, ChatContext, ChatError, ChatEvent, Direction, Generation, NextPrompt,
    StopHandle, TokenizerState, TurnOverrides, UnsavedReply,
};
use adamantine_app::display::{DisplaySettings, ShownMessage};
use adamantine_app::message_header::{MessageAuthors, sent_label};
use adamantine_app::prompt::{Activation, RoleNames};
use adamantine_app::server_template::TemplateSuggestion;
use adamantine_core::character::CharacterId;
use adamantine_core::commands::{self, CommandInfo, Input};
use adamantine_core::config::{ChatWidth, FilesConfig};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::{NodeId, Role, Session, now_iso8601};
use adamantine_core::text::error_chain;
use gpui::{
    AnyWindowHandle, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, Hsla, Image, InteractiveElement as _, IntoElement, ParentElement,
    Pixels, Render, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, Task, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Enter, Escape, InputContent, InputEvent, Position, TextareaState};
use gpui_component::text::TextViewState;
use gpui_component::{ActiveTheme as _, v_flex};
use tokio::sync::oneshot;

pub use self::attach::thumbnail_selector;
use self::attachment_viewer::AttachmentViewer;
pub use self::attachment_viewer::{
    ATTACHMENT_VIEWER_COPY_SELECTOR, ATTACHMENT_VIEWER_NAME_SELECTOR, ATTACHMENT_VIEWER_SELECTOR,
    ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR, ATTACHMENT_VIEWER_SUMMARY_SELECTOR,
    ATTACHMENT_VIEWER_TEXT_SELECTOR, ViewedAttachment,
};
pub use self::code_blocks::CODE_BLOCK_GONE;
use self::code_blocks::{Copied, CopyFeedback};
use self::command_drawer::MacroListing;
pub use self::command_drawer::{
    COMMAND_DRAWER_HEADING_SELECTOR, COMMAND_DRAWER_SELECTOR, DrawerOption,
    MACRO_LIST_FAILURE_SELECTOR, NEW_MACRO_ROW_SELECTOR, drawer_category_selector,
    drawer_macro_row_selector, drawer_row_selector,
};
use self::composer_edit::{COMMANDS_WHILE_EDITING, ComposerEdit, HeldComposerEdit};
use self::condensing::{ActiveCondensing, CondensingRequest};
pub(crate) use self::file_rows::token_count;
pub use self::file_rows::{AttachedFile, attachment_chip_selector};
pub use self::mention_drawer::{MENTION_DRAWER_SELECTOR, mention_row_selector};
use self::pending_attachments::PendingAttachments;
pub(crate) use self::pending_write::PendingWrite;
pub use self::portrait_viewer::PORTRAIT_VIEWER_SELECTOR;
pub use self::prompt_rail::{PROMPT_PREVIEW_SELECTOR, PROMPT_RAIL_SELECTOR, prompt_tick_selector};
pub(crate) use self::prompt_reads::PromptReads;
use self::steering::{ForcedMessage, WhoSpeaksNext};
pub use self::steering::{
    NEXT_ROUND_SELECTOR, SpeakerChoices, WHO_SPEAKS_NEXT_STATUS_SELECTOR, speaker_choice_selector,
};
pub use self::summary_row::{
    NOT_SENT_DIVIDER_SELECTOR, SUMMARY_SAVE_WAITS, summary_failure_selector,
    summary_regenerate_selector, summary_toggle_selector,
};
pub use self::template_banner::TemplateBannerAction;
use crate::command_suggestions::{AcceptKey, Acceptance, Suggestions, macro_name_prefix};
use crate::composer_chips::{ChainTurn, ChipKind, ComposerChips};
use crate::copy_feedback::Confirmation;
use crate::keyboard::{CursorDirection, MESSAGES_CONTEXT, NextItem, PreviousItem, cursor_step};
use crate::markdown::prepare;
use crate::mention_suggestions::MentionSuggestions;
use crate::panes::CHAT_SELECTOR;
use crate::row_menu::RowMenu;
use crate::slash_commands::{self, Action};
use crate::theme;
use crate::theme::app_colours::speaker_colour;
use crate::tokio_bridge::{self, TokioBridgeError};

mod attach;
mod attachment_viewer;
mod code_blocks;
mod command_drawer;
mod composer;
mod composer_edit;
mod condensing;
mod dock;
mod external_files;
mod file_rows;
mod mention_drawer;
mod message_actions;
mod message_row;
mod pending_attachments;
mod pending_write;
mod portrait_viewer;
mod prompt_rail;
mod prompt_reads;
mod steering;
mod summary_row;
mod template_banner;
mod turn_prompt_preview;
mod viewer_summary;

pub const MESSAGE_LIST_SELECTOR: &str = "chat-messages";
/// Names each row's wrapper in the message column, which all have the column's bounds.
pub const MESSAGE_COLUMN_SELECTOR: &str = "chat-message-column";
/// Names the dock under the messages, which has the message column's bounds.
pub const DOCK_SELECTOR: &str = "chat-dock";
pub const DRAFT_SELECTOR: &str = "chat-draft";
pub const COMPOSER_SELECTOR: &str = "chat-composer";
pub const DOCKED_BANNER_SELECTOR: &str = "docked-banner";
/// Names the close button of the docked banner.
pub const BANNER_DISMISS_SELECTOR: &str = "docked-banner-dismiss";
pub const CONDENSE_RETRY_SELECTOR: &str = "condense-retry";
pub const CONDENSE_DETAILS_SELECTOR: &str = "condense-details";
pub const REVIEW_SESSION_ROLES_SELECTOR: &str = "review-session-roles";
pub const CHOOSE_CHARACTER_SELECTOR: &str = "choose-character";
pub const TEMPLATE_SWITCH_SELECTOR: &str = "template-banner-switch";
pub const TEMPLATE_COMPARE_SELECTOR: &str = "template-banner-compare";
pub const TEMPLATE_OPEN_PRESETS_SELECTOR: &str = "template-banner-open-presets";
pub const TEMPLATE_DISMISS_SELECTOR: &str = "template-banner-dismiss";
pub const RETRY_SELECTOR: &str = "chat-retry";
pub const SEND_SELECTOR: &str = "chat-send";
pub const STOP_SELECTOR: &str = "chat-stop";
pub const CHAT_ERROR_SELECTOR: &str = "chat-error";
pub const UNAVAILABLE_SELECTOR: &str = "chat-unavailable";
/// Names the token count of the context strip under the composer.
pub const CONTEXT_STRIP_SELECTOR: &str = "chat-context-strip";
/// Names the hint of the context strip that says which keys send.
pub const SEND_HINT_SELECTOR: &str = "chat-send-hint";
/// Names the card that holds the composer's text and its footer.
pub const COMPOSER_CARD_SELECTOR: &str = "chat-composer-card";
/// Names the paperclip that attaches files to the draft.
pub const ATTACH_SELECTOR: &str = "chat-attach";
/// Names the area of the composer card that holds the thumbnails and the refusals.
pub const ATTACHMENTS_SELECTOR: &str = "chat-attachments";
/// Names the prompt over the composer card while files are dragged over it.
pub const DROP_TO_ATTACH_SELECTOR: &str = "chat-drop-to-attach";
/// Names the paste row's button that pastes the path as text.
pub const PASTE_AS_TEXT_SELECTOR: &str = "chat-paste-as-text";
/// Names the paste row's button that attaches the pasted path's file.
pub const PASTE_ATTACH_SELECTOR: &str = "chat-paste-attach";
/// Names each refusal line of the attachment area.
pub const ATTACH_REFUSAL_SELECTOR: &str = "chat-attach-refusal";
/// Names the line over the composer card while a reply generates.
pub const WRITING_STATUS_SELECTOR: &str = "chat-writing-status";
/// Names the live region of that line that announces who is replying in a group.
pub const REPLYING_STATUS_SELECTOR: &str = "chat-replying-status";
/// Names the "Stop (Esc)" text of that line.
pub const STATUS_STOP_SELECTOR: &str = "chat-writing-status-stop";
pub const DRAFT_BODY_SELECTOR: &str = "chat-draft-body";
/// Names the mark on a reply that arrived but could not be stored.
pub const UNSAVED_DRAFT_SELECTOR: &str = "chat-draft-unsaved";
pub const SAVE_UNSAVED_SELECTOR: &str = "chat-draft-save";
pub const DRAFT_REASONING_TOGGLE_SELECTOR: &str = "chat-draft-reasoning";
pub const DRAFT_REASONING_BODY_SELECTOR: &str = "chat-draft-reasoning-body";
pub const EDITOR_SELECTOR: &str = "chat-edit-editor";
pub const EDIT_SAVE_SELECTOR: &str = "chat-edit-save";
pub const EDIT_CANCEL_SELECTOR: &str = "chat-edit-cancel";
/// Names the line over the composer card while it holds a user message being edited.
pub const COMPOSER_EDIT_SELECTOR: &str = "chat-composer-edit";
/// Names that line's Cancel, which ends the edit and brings back the draft it set aside.
pub const COMPOSER_EDIT_CANCEL_SELECTOR: &str = "chat-composer-edit-cancel";
/// The inline note a slash command leaves under the messages.
pub const COMMAND_NOTE_SELECTOR: &str = "chat-command-note";

/// Names a message row's root element so headless tests can find where it was laid out.
pub fn message_selector(index: usize) -> String {
    format!("chat-message-{index}")
}

/// Names the rendered markdown of a message row.
pub fn body_selector(index: usize) -> String {
    format!("chat-message-{index}-body")
}

/// Names the block that shows a message row's exact stored text.
pub fn raw_selector(index: usize) -> String {
    format!("chat-message-{index}-raw")
}

pub fn raw_toggle_selector(index: usize) -> String {
    format!("chat-message-{index}-raw-toggle")
}

/// Names the toggle over the reasoning of a message row that has reasoning.
pub fn reasoning_toggle_selector(index: usize) -> String {
    format!("chat-message-{index}-reasoning")
}

/// Names the reasoning text of a message row, which is only laid out while it is expanded.
pub fn reasoning_body_selector(index: usize) -> String {
    format!("chat-message-{index}-reasoning-body")
}

/// Names the brain icon in the toggle over the reasoning of row `index`.
pub fn thought_brain_selector(index: usize) -> String {
    format!("chat-message-{index}-thought-brain")
}

/// Names the chevron in the toggle over the reasoning of row `index`: the one that points up
/// while the reasoning is `open`, and down while it is not.
pub fn thought_chevron_selector(index: usize, open: bool) -> String {
    let direction = if open { "up" } else { "down" };
    format!("chat-message-{index}-thought-chevron-{direction}")
}

pub fn retry_row_selector(index: usize) -> String {
    format!("chat-message-{index}-retry")
}

pub fn edit_selector(index: usize) -> String {
    format!("chat-message-{index}-edit")
}

pub fn fork_selector(index: usize) -> String {
    format!("chat-message-{index}-fork")
}

pub fn copy_selector(index: usize) -> String {
    format!("chat-message-{index}-copy")
}

pub fn previous_selector(index: usize) -> String {
    format!("chat-message-{index}-previous")
}

pub fn next_selector(index: usize) -> String {
    format!("chat-message-{index}-next")
}

pub fn header_portrait_selector(index: usize) -> String {
    format!("chat-message-{index}-portrait")
}

/// Names the author's name in a message row's header.
pub fn author_selector(index: usize) -> String {
    format!("chat-message-{index}-author")
}

pub fn timestamp_selector(index: usize) -> String {
    format!("chat-message-{index}-timestamp")
}

/// Names the display rule badge in the header of message row `index`.
pub fn display_rules_badge_selector(index: usize) -> String {
    format!("chat-message-{index}-display-rules")
}

/// The action pill of message row `index`, rendered under this name only while it is visible.
pub fn shown_actions_selector(index: usize) -> String {
    format!("chat-shown-actions-{index}")
}

/// Names the "i/n" branch indicator of a message row, shown when the message has siblings.
pub fn branch_indicator_selector(index: usize) -> String {
    format!("chat-message-{index}-branch")
}

/// What Ctrl/Cmd+K types into the empty composer to open the command drawer.
const DRAWER_TRIGGER: &str = "/";
/// Changes pause this long before the next prompt is counted, so a burst of keystrokes costs one
/// count.
pub(crate) const COUNT_DEBOUNCE: Duration = Duration::from_millis(300);
/// How often the line over the composer counts another second of a reply.
const STATUS_TICK: Duration = Duration::from_secs(1);
/// What is docked under the messages is this far in from the pane's sides and its bottom.
const DOCK_PADDING_X: Pixels = px(16.);
const DOCK_PADDING_BOTTOM: Pixels = px(12.);
const COMPOSER_MAX_ROWS: usize = 8;
const RAW_MAX_ROWS: usize = 30;
/// Shown in place of a reply that has not produced any text yet.
const WAITING_FOR_REPLY: &str = "...";
const EMPTY_REPLY: &str = "The model returned an empty reply";
const REPLY_REMOVED_BY_RULES: &str = "The prompt receive rules removed the whole reply";
/// Fractional scroll offsets and sub-pixel layout leave the viewport a hair short of the end.
const BOTTOM_TOLERANCE_PX: f32 = 2.0;

/// One message of the open session's visible branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    /// The stored message, or `None` for one that is still being stored.
    pub node_id: Option<NodeId>,
    pub role: Role,
    /// The character the message records as having written it.
    speaker: Option<CharacterId>,
    /// When it was sent, as the header shows it.
    sent_at: String,
    /// The text as shown and copied: the stored text with the display rules applied and the
    /// character and persona names filled in, without the thinking that is shown apart.
    pub text: String,
    /// Names of the display rules matching the stored text, in rule list order.
    matched_display_rules: Vec<String>,
    /// The model's thinking, shown above the text and collapsible.
    pub reasoning: Option<String>,
    /// How long the thinking took, when that was recorded.
    pub thought_seconds: Option<u32>,
    /// The text as stored, which is what an edit starts from.
    pub stored_text: String,
    /// Zero-based position among the versions of the message, as
    /// [`adamantine_app::branches::siblings`] counts them.
    pub sibling_index: usize,
    /// How many versions the message has, itself included.
    pub sibling_count: usize,
    /// The files of the file snapshots right above a user message, in order. On a System
    /// message they make it the "File" row of a run of file snapshots with no user message
    /// after it; no other message has any.
    pub attachments: Vec<AttachedFile>,
}

impl ChatMessage {
    /// A message of `role` that is still being stored as `stored`, shown the way `display` and
    /// `names` show it once it is stored.
    fn pending(
        role: Role,
        stored: &str,
        display: &DisplaySettings,
        names: Option<&RoleNames>,
    ) -> Self {
        let shown = display.shown(role, stored, names);
        Self {
            node_id: None,
            role,
            speaker: None,
            sent_at: sent_label(&now_iso8601()),
            stored_text: stored.to_owned(),
            text: shown.text,
            matched_display_rules: shown.matched_display_rules,
            reasoning: shown.reasoning,
            thought_seconds: None,
            sibling_index: 0,
            sibling_count: 1,
            attachments: Vec::new(),
        }
    }

    /// The position among the siblings as "i/n" (counting from 1), when there are any.
    pub fn branch_label(&self) -> Option<String> {
        (self.sibling_count > 1)
            .then(|| format!("{}/{}", self.sibling_index + 1, self.sibling_count))
    }
}

/// The rows of the session's visible branch, first to last, as the chat shows them, with its
/// file snapshots folded into the rows they belong to. `shown` is that branch as
/// [`adamantine_app::display::shown_branch`] renders it.
#[expect(
    clippy::expect_used,
    reason = "every id of the visible branch is a node of the tree it came from"
)]
pub fn visible_messages(session: &Session, shown: Vec<ShownMessage>) -> Vec<ChatMessage> {
    let messages = session
        .tree
        .current_branch_ids()
        .iter()
        .zip(shown)
        .map(|(&id, shown)| {
            let node = session
                .tree
                .node(id)
                .expect("the visible branch holds only messages of the tree");
            let (sibling_index, sibling_count) = branches::siblings(session, id)
                .expect("the visible message is one of its own versions");
            ChatMessage {
                node_id: Some(id),
                role: node.message.role,
                speaker: node.message.speaker.clone(),
                sent_at: sent_label(&node.message.timestamp),
                text: shown.text,
                matched_display_rules: shown.matched_display_rules,
                reasoning: shown.reasoning,
                thought_seconds: node.message.thought_seconds,
                stored_text: node.message.content.clone(),
                sibling_index,
                sibling_count,
                attachments: Vec::new(),
            }
        })
        .collect();
    file_rows::fold_file_snapshots(messages)
}

/// The open session as the chat pane shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownSession {
    pub id: String,
    pub name: String,
    pub message_count: usize,
    pub messages: Vec<ChatMessage>,
    /// Who the message headers name, and the names that fill each message's macros.
    pub authors: MessageAuthors,
    /// How a group picks its next speaker; `None` for a session that is not a group.
    pub(crate) speaker_mode: Option<ChatMode>,
    /// Whether a new round of the group's turn chain finds a member to speak, as
    /// [`likely_next_speaker`] gives it; `false` for a session that is not a group.
    ///
    /// [`likely_next_speaker`]: adamantine_app::sessions::likely_next_speaker
    pub(crate) new_round_speaks: bool,
    pub(crate) role_problem: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatViewEvent {
    /// A generation ended: the reply, the partial reply or only the user message is stored.
    Settled,
    /// A slash command was submitted from the composer. The owner runs it.
    Command(&'static CommandInfo),
    /// The composer submitted a Macro invocation for the owner to expand.
    RunMacro(String),
    /// The command drawer entered Macro mode and needs the stored Macros. The owner reads them off the
    /// foreground and gives them back to the view.
    ListMacros,
    /// The command drawer's "New macro…" row was taken. The owner opens Library › Macros at a
    /// new draft.
    NewMacro,
    /// The user asked to move to the sibling of this message in the given direction.
    SwitchBranch {
        node_id: NodeId,
        direction: Direction,
    },
    /// The user asked for a new session that holds the conversation up to this message.
    Fork { node_id: NodeId },
    /// A count starts while the server cannot count, so it estimates. The owner probes the
    /// server again, which reconnects the chat with a new counter once the server answers.
    TokenizerFailed,
    /// A turn read `config.toml` and the chat now shows messages the way that read says, so a
    /// hand edit to the regex rules or the reasoning preset shows from the turn that uses it.
    /// The owner shows the sessions it lists and opens the same way.
    DisplayRead,
    /// Condensing stored a Summary in the open session. The owner shows the session again.
    Condensed,
    /// A button of the Server template banner. The owner acts on the suggestion it shows.
    Template(TemplateBannerAction),
    /// What sending would build may have changed: the composer, the shown session or the
    /// connection, and with it the presets. The owner renders the turn prompt previews again.
    PromptChanged,
    /// The Review button of the role banner was pressed. A chat keeps its character and persona,
    /// so the owner opens the Library, where a role that cannot be read is repaired.
    ReviewRoles,
}

/// The header over one message row.
#[derive(Clone, Debug)]
pub struct MessageHeader {
    /// The author, which is also what a portrait without a picture is drawn from.
    pub name: String,
    /// When the message was sent. The reply streaming in has no time yet.
    pub sent_at: Option<String>,
    pub picture: Option<Arc<Image>>,
    /// The colour of the name: from the speaker palette for a group reply whose speaker is in
    /// the cast, by their position in it; otherwise the text's own colour.
    pub name_colour: Option<Hsla>,
}

/// The member a group's reply streaming in is by.
#[derive(Clone, Debug)]
struct DraftSpeaker {
    id: CharacterId,
    name: String,
}

/// Who answers in the open session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answerer {
    /// One reply, by the session's character or by no one.
    Solo,
    /// A group's turn chain (ADR-0019), one member after another.
    Cast,
}

/// Whether the message list keeps its end in view as text arrives. It follows while the view is
/// at the bottom, stops when the user scrolls away, and resumes when they return.
#[derive(Debug)]
struct AutoFollow {
    following: bool,
}

impl AutoFollow {
    fn new() -> Self {
        Self { following: true }
    }

    fn following(&self) -> bool {
        self.following
    }

    fn resume(&mut self) {
        self.following = true;
    }

    /// Records where a scroll left the list. GPUI's offset runs from zero down to minus the
    /// largest offset.
    fn scrolled_to(&mut self, offset_y: f32, max_offset_y: f32) {
        self.following = at_bottom(offset_y, max_offset_y);
    }
}

fn at_bottom(offset_y: f32, max_offset_y: f32) -> bool {
    -offset_y >= max_offset_y - BOTTOM_TOLERANCE_PX
}

enum DraftReasoning {
    Thinking,
    Finished { seconds: Option<u32> },
}

pub(crate) fn thought_label(seconds: Option<u32>) -> String {
    match seconds {
        Some(seconds) => format!("Thought for {seconds}s"),
        None => "Thought".to_owned(),
    }
}

/// The message that submitting `composed` would send, empty when it would send none because it
/// is a command.
fn message_text(composed: &str) -> &str {
    match commands::parse_input(composed) {
        Input::Message(body) => body,
        Input::Command { .. } | Input::Unknown { .. } => "",
    }
}

/// What the user is told when a request did not produce a reply.
fn describe_failure(url: &str, status: Option<u16>, detail: &str) -> String {
    match (status, detail.trim()) {
        (Some(status), "") => format!("Request to {url} failed with HTTP status {status}."),
        (Some(status), detail) => {
            format!("Request to {url} failed with HTTP status {status}: {detail}")
        }
        (None, detail) => format!("Could not reach {url}: {detail}"),
    }
}

/// What the user asked of the model or the stored branch.
#[derive(Clone)]
enum Request {
    /// A new message, stored as typed after a file snapshot of each of its attachments, to be
    /// answered.
    Send {
        text: String,
        attachments: Vec<Attachment>,
    },
    /// Another try at the answer to the last stored message, which is the user's.
    Retry,
    /// More text in the assistant reply at the head of the branch.
    Continue,
    /// Another reply to the user message that this reply answers.
    RetryReply(NodeId),
    /// A user message edited in the composer, stored as a new version of it with `attachments`
    /// and answered.
    EditUser {
        node_id: NodeId,
        text: String,
        attachments: Vec<Attachment>,
    },
    /// A forced turn in a group: `speaker` replies once, after `message` when there is one.
    Forced {
        speaker: CharacterId,
        message: Option<ForcedMessage>,
    },
    /// The turn chain of a group again from the head, in a new round, posting nothing.
    Next,
    /// Edits a Summary in place or stores an edited reply as a sibling, from the message's row.
    /// Neither asks for a reply, and `role` is never [`Role::User`].
    Edit {
        node_id: NodeId,
        role: Role,
        /// The stored text the edit started from.
        original: String,
        text: String,
    },
}

impl Request {
    fn generates(&self) -> bool {
        !matches!(self, Self::Edit { .. })
    }

    /// How the turn chain starts for this request when `answerer` answers it, or `None` for a
    /// request answered by one reply or none.
    fn chain_start(&self, answerer: Answerer) -> Option<ChainStart<'_>> {
        match (self, answerer) {
            (Self::Send { text, attachments }, Answerer::Cast) => {
                Some(ChainStart::AfterMessage(UserMessage { text, attachments }))
            }
            (
                Self::EditUser {
                    node_id,
                    text,
                    attachments,
                },
                Answerer::Cast,
            ) => Some(ChainStart::AfterEdit {
                node_id: *node_id,
                message: UserMessage { text, attachments },
            }),
            (Self::Retry | Self::Next, Answerer::Cast) => Some(ChainStart::Rerun),
            (Self::Forced { speaker, message }, Answerer::Cast) => Some(ChainStart::Forced {
                speaker: speaker.clone(),
                message: message.as_ref().map(|message| UserMessage {
                    text: &message.text,
                    attachments: &message.attachments,
                }),
            }),
            _ => None,
        }
    }

    /// What condensing before this request reads: the branch the reply is asked from and what
    /// the request stores after it. `None` for a request that asks for no reply, which only
    /// waits for condensing under way.
    fn condensing_target(&self) -> Option<CondensingRequest> {
        let automatic = |replaced, sent| Some(CondensingRequest::Automatic { replaced, sent });
        match self {
            Self::Send { text, attachments } => {
                automatic(None, chat::sent_messages(text, attachments))
            }
            Self::Forced {
                message: Some(message),
                ..
            } => automatic(
                None,
                chat::sent_messages(&message.text, &message.attachments),
            ),
            Self::Retry | Self::Continue | Self::Next | Self::Forced { message: None, .. } => {
                automatic(None, Vec::new())
            }
            Self::RetryReply(node_id) => automatic(Some(*node_id), Vec::new()),
            Self::EditUser {
                node_id,
                text,
                attachments,
            } => Some(CondensingRequest::Edit {
                node_id: *node_id,
                text: text.clone(),
                attachments: attachments.clone(),
            }),
            Self::Edit { .. } => None,
        }
    }

    /// What answers the same message again once this one failed.
    fn after_failure(&self) -> Self {
        match self {
            Self::RetryReply(node_id) => Self::RetryReply(*node_id),
            Self::Continue => Self::Continue,
            Self::Next => Self::Next,
            Self::Forced { speaker, .. } => Self::Forced {
                speaker: speaker.clone(),
                message: None,
            },
            Self::Send { .. } | Self::Retry | Self::EditUser { .. } | Self::Edit { .. } => {
                Self::Retry
            }
        }
    }
}

/// What a request left running.
enum Started {
    Generating(Generation),
    /// A group's turn chain.
    Chain(Chain),
    Stored,
}

impl From<Regeneration> for Started {
    fn from(regeneration: Regeneration) -> Self {
        match regeneration {
            Regeneration::Chain(chain) => Self::Chain(chain),
            Regeneration::Solo(generation) => Self::Generating(generation),
        }
    }
}

/// Starts `request` in the session `session_id`, answered by `answerer`. In a group a message,
/// an edited one, and another try at the answer to the user's last one run the turn chain, and
/// a reply is retried or continued by the member it records.
fn run_request(
    ctx: &ChatContext,
    session_id: &str,
    request: &Request,
    answerer: Answerer,
    stop: StopHandle,
) -> anyhow::Result<Started> {
    Ok(match (request, answerer) {
        (Request::RetryReply(node_id), Answerer::Cast) => {
            turn_chain::retry_group_reply(ctx, session_id, *node_id, stop)?.into()
        }
        (Request::Continue, Answerer::Cast) => {
            turn_chain::continue_group_reply(ctx, session_id, stop)?.into()
        }
        _ => match request.chain_start(answerer) {
            Some(start) => Started::Chain(start_chain(
                ctx,
                session_id,
                start,
                TurnOverrides::default(),
                stop,
            )?),
            None => run_solo_request(ctx, session_id, request, stop)?,
        },
    })
}

fn run_solo_request(
    ctx: &ChatContext,
    session_id: &str,
    request: &Request,
    stop: StopHandle,
) -> anyhow::Result<Started> {
    Ok(match request {
        Request::Send { text, attachments } => {
            Started::Generating(chat::send(ctx, session_id, text, attachments, stop)?)
        }
        Request::Retry => Started::Generating(chat::retry(ctx, session_id, stop)?),
        Request::Continue => Started::Generating(chat::continue_reply(ctx, session_id, stop)?),
        Request::RetryReply(node_id) => {
            Started::Generating(branches::retry_reply(ctx, session_id, *node_id, stop)?)
        }
        Request::Edit {
            node_id,
            role: Role::Summary,
            original,
            text,
        } => {
            adamantine_app::condensing::edit_summary(ctx, session_id, *node_id, original, text)?;
            Started::Stored
        }
        Request::EditUser {
            node_id,
            text,
            attachments,
        } => Started::Generating(branches::edit_user_message(
            ctx,
            session_id,
            *node_id,
            text,
            attachments,
            stop,
        )?),
        Request::Edit { node_id, text, .. } => {
            branches::edit_reply(ctx, session_id, *node_id, text)?;
            Started::Stored
        }
        Request::Forced { .. } | Request::Next => {
            return Err(ChatError::NotAGroup {
                id: session_id.to_owned(),
            }
            .into());
        }
    })
}

/// A generation the view is following. Dropping it, whether the view moved to another session or
/// went away, stops the generation, even one whose request is still being stored.
struct ActiveGeneration {
    stop: StopHandle,
    request: Request,
    /// The messages shown before the request changed them, shown again if it is refused.
    before: Vec<ChatMessage>,
    /// When the request was made, which the line over the composer counts from.
    started_at: Instant,
    /// Whether the request still waits for condensing, which Stop then cancels instead.
    awaits_condensing: bool,
    /// How many replies a group's turn chain has stored so far.
    chain_replies: usize,
    /// The condensing the request asks for once the condensing it waits for has ended, unless
    /// Stop cancels the wait first.
    condense_after_wait: Option<CondensingRequest>,
    _events: Task<()>,
    /// Redraws that line as the seconds pass, while a reply is wanted.
    _tick: Option<Task<()>>,
}

impl Drop for ActiveGeneration {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// An edit that was refused while another message was open in the editor, which takes it back
/// once that message is closed there.
struct HeldEdit {
    node_id: NodeId,
    role: Role,
    original: String,
    text: String,
}

/// A message whose text is being edited in place.
struct Editing {
    node_id: NodeId,
    role: Role,
    original: String,
    state: Entity<TextareaState>,
    _subscription: Subscription,
}

/// The rendered markdown of one row and what it was prepared from, so that a row whose text has
/// not changed is not parsed again.
struct RowBody {
    /// The text the row was last prepared from.
    text: String,
    /// That text as the renderer was handed it.
    markdown: String,
    /// Whether that text has a table, which needs the whole width of the message's column.
    has_table: bool,
    state: Entity<TextViewState>,
}

impl RowBody {
    fn new(cx: &mut App) -> Self {
        Self {
            text: String::new(),
            markdown: String::new(),
            has_table: false,
            state: cx.new(|cx| TextViewState::markdown("", cx)),
        }
    }

    /// Shows `text`, parsing it only when it differs from the text shown now.
    fn show(&mut self, text: &str, cx: &mut App) {
        if self.text == text {
            return;
        }
        let prepared = prepare(text);
        self.state
            .update(cx, |state, cx| state.set_text(&prepared.markdown, cx));
        text.clone_into(&mut self.text);
        self.markdown = prepared.markdown;
        self.has_table = prepared.has_table;
    }
}

pub struct ChatView {
    /// The window the chat is in, through which the composer's placeholder is set.
    window: AnyWindowHandle,
    display: Arc<DisplaySettings>,
    /// The rendered markdown of each message row, by position, kept in step with the messages as
    /// the view renders.
    bodies: Vec<RowBody>,
    /// The rendered markdown of the reply streaming in.
    draft_body: RowBody,
    /// The reply streaming in as it is shown, updated as the view renders.
    draft_shown: Option<ShownMessage>,
    /// The status line's text as it was last drawn.
    drawn_status: Option<String>,
    /// The messages whose stored text is shown instead of the rendered message, each in a
    /// read-only field so it can be selected.
    raw: HashMap<NodeId, Entity<TextareaState>>,
    /// The Summaries whose whole text is shown rather than its first lines.
    expanded_summaries: HashSet<NodeId>,
    /// The Summaries whose first lines, as last drawn, leave some of their text out.
    cut_summaries: HashSet<NodeId>,
    /// Why the last regeneration of each Summary failed, shown on its row until it is
    /// regenerated or edited, or another session is shown.
    summary_failures: HashMap<NodeId, SharedString>,
    /// The messages whose reasoning the user opened or closed, and which of the two. The others
    /// follow `show_thinking`.
    reasoning_choices: HashMap<NodeId, bool>,
    draft_reasoning_choice: Option<bool>,
    draft_reasoning: DraftReasoning,
    /// Whether reasoning starts expanded.
    show_thinking: bool,
    /// The row the pointer is over.
    hovered_row: Option<usize>,
    /// The Copy button that confirms the last copy, while it does.
    copy_feedback: Option<Confirmation<CopyFeedback>>,
    row_menu: Entity<RowMenu>,
    shown: Option<ShownSession>,
    /// Where replies are requested from. Each turn and each count reads `config.toml` again
    /// through it.
    connection: Option<ChatConnection>,
    generation: Option<ActiveGeneration>,
    /// Condensing the shown session's branch, while it runs.
    condensing: Option<ActiveCondensing>,
    /// Why the last condensing failed, which the docked banner reports until a later one
    /// succeeds or another session is shown.
    condense_failure: Option<SharedString>,
    draft: Option<String>,
    /// The member `draft` is by, in a group.
    draft_speaker: Option<DraftSpeaker>,
    /// The reply `draft` shows when it arrived but could not be stored. It stays on screen, so
    /// the user keeps what they read, until it is saved, or the next request or session.
    unsaved_reply: Option<UnsavedReply>,
    /// Saving `unsaved_reply`, while that runs.
    reply_save: Option<Task<()>>,
    reasoning: String,
    error: Option<SharedString>,
    /// Why nothing can be sent, while the settings the chat needs are not loaded.
    unavailable: Option<SharedString>,
    /// What answers again the message a failure left unanswered.
    retry: Option<Request>,
    /// A retry or edit asked for while a generation runs, started once that generation has ended
    /// and the owner has shown what it stored.
    queued: Option<Request>,
    /// Whether a generation has ended and the owner has not yet shown the session as stored
    /// since. Until it does, the reply stays on screen as it streamed, so the row that has the
    /// focus keeps it, and nothing new is started from what is on screen.
    awaiting_reload: bool,
    /// What a slash command, or an action that cannot be done yet, wants to tell the user, shown
    /// under the messages until they type, send or switch session.
    note: Option<SharedString>,
    /// The role problem whose banner the user closed.
    dismissed_role_problem: Option<SharedString>,
    /// What the Server template banner offers, shown on whichever session is open.
    template_suggestion: Option<TemplateSuggestion>,
    /// The commands matching the command name being typed, which the command drawer lists.
    suggestions: Option<Suggestions>,
    /// The Macros the command drawer lists while the composer holds a Macro name being typed.
    macro_listing: MacroListing,
    /// The characters matching the mention being typed, which the mention drawer lists.
    mentions: Option<MentionSuggestions>,
    /// Whether the "Who speaks next?" banner is shown.
    who_speaks_next: WhoSpeaksNext,
    /// Scrolls the command drawer's rows to keep the highlighted one in view.
    drawer_scroll: ScrollHandle,
    /// Where the chat pane's top edge was painted, which bounds the drawer's height.
    chat_top: Rc<Cell<Option<Pixels>>>,
    /// Where the composer card's top edge was painted, which the drawer rests on.
    card_top: Rc<Cell<Option<Pixels>>>,
    editing: Option<Editing>,
    held_edit: Option<HeldEdit>,
    /// The user message the composer holds for editing, and the draft it set aside.
    composer_edit: Option<ComposerEdit>,
    /// An edit refused while another was open in the composer, opened once that one is
    /// cancelled.
    held_composer_edit: Option<HeldComposerEdit>,
    composer: Entity<TextareaState>,
    /// Whether Enter sends what is composed. Otherwise Shift+Enter does, and Enter adds a line.
    send_with_enter: bool,
    /// How much of the pane the message column and the dock take.
    chat_width: ChatWidth,
    /// Held by the composer's round button, whether it reads Send or Stop.
    action_focus: FocusHandle,
    chips: Entity<ComposerChips>,
    /// The Active entries of the last prompt sent in each session since the app started, by
    /// session id. They are not stored.
    active_entries: HashMap<String, Vec<Activation>>,
    focus_handle: FocusHandle,
    message_focus: Vec<FocusHandle>,
    /// The portrait tile of each row, which a pictured author's tile is a tab stop by.
    portrait_focus: Vec<FocusHandle>,
    /// The focus of each file chip, by row and then chip.
    chip_focus: Vec<Vec<FocusHandle>>,
    /// The open attachment viewer, which is gone once its dialog is.
    viewer: Option<WeakEntity<AttachmentViewer>>,
    scroll: ScrollHandle,
    follow: AutoFollow,
    /// The message whose tick on the prompt rail the pointer is on.
    hovered_prompt: Option<usize>,
    /// Whether the connection's tokenizer has failed to count since it was reported.
    tokenizer_state: TokenizerState,
    /// How many messages the shown session's last count left out, where the next one starts
    /// looking.
    last_drop: usize,
    prompt_tokens: Option<usize>,
    /// The most tokens the counted prompt may take, under the config it was counted with.
    context_limit: Option<usize>,
    /// The count under way. Replacing it drops what it would still have shown.
    count_task: Option<Task<()>>,
    /// The latest change to the sessions, such as the open one's sampling preset or persona,
    /// which a request waits for so that it reads what the user picked.
    session_write: Option<PendingWrite>,
    /// The database reads of counts, which go on after their task is dropped.
    prompt_reads: PromptReads,
    /// Whether files dragged from the platform are over the composer, where a drop attaches
    /// rather than imports.
    file_drag_over_composer: bool,
    /// A pasted path to a file, offered for attaching in its text's place.
    paste_offer: Option<external_files::PasteOffer>,
    /// The lookups of pasted paths started so far, which names the latest.
    paste_lookups: u64,
    /// How many lookups of pasted paths hold a thread now, shared with each lookup's thread,
    /// which gives its place back when the filesystem answers.
    running_lookups: Arc<AtomicUsize>,
    /// Paste as text, which takes the focus when the row is shown.
    paste_focus: FocusHandle,
    /// The paste row, which tells whether anything in it has the focus.
    paste_row_focus: FocusHandle,
    /// The files attached to the draft, which a send stores ahead of its text.
    attachments: PendingAttachments,
    /// The settings' `[files]`, as last read: whether attaching is on, and the per-message cap.
    files: FilesConfig,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatViewEvent> for ChatView {}

impl Focusable for ChatView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ChatView {
    /// A chat showing messages the way `display` says. The reply streaming in is shown through
    /// the same display rules as the stored messages.
    pub fn new(display: Arc<DisplaySettings>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, COMPOSER_MAX_ROWS)
                .submit_on_enter(true)
                .placeholder(composer::placeholder_for(None))
        });
        let subscription = cx.subscribe_in(
            &composer,
            window,
            |view, _, event: &InputEvent, window, cx| match event {
                // With "Send with Enter" off, the text area also reports the Enter that added
                // a line.
                InputEvent::PressEnter { secondary, shift }
                    if *secondary || (view.send_with_enter && !shift) =>
                {
                    view.submit_composer(window, cx);
                }
                InputEvent::Change => view.draft_changed(cx),
                InputEvent::Focus => {
                    view.list_commands_for_draft(cx);
                    view.list_mentions_for_draft(cx);
                }
                // Switching to another window reports a blur too, and the drawer is still wanted
                // on the way back.
                InputEvent::Blur if window.is_window_active() => view.close_command_list(cx),
                InputEvent::PressEnter { .. } | InputEvent::Blur => {}
            },
        );
        let draft_body = RowBody::new(cx);
        let rows_changed = cx.observe_in(&cx.entity(), window, |view, _, window, cx| {
            view.keep_focus_on_drawn_rows(window, cx);
        });
        Self {
            window: window.window_handle(),
            display,
            bodies: Vec::new(),
            draft_body,
            draft_shown: None,
            drawn_status: None,
            raw: HashMap::new(),
            expanded_summaries: HashSet::new(),
            cut_summaries: HashSet::new(),
            summary_failures: HashMap::new(),
            reasoning_choices: HashMap::new(),
            draft_reasoning_choice: None,
            draft_reasoning: DraftReasoning::Thinking,
            show_thinking: false,
            hovered_row: None,
            copy_feedback: None,
            row_menu: cx.new(|_| RowMenu::default()),
            shown: None,
            connection: None,
            generation: None,
            condensing: None,
            condense_failure: None,
            draft: None,
            draft_speaker: None,
            unsaved_reply: None,
            reply_save: None,
            reasoning: String::new(),
            error: None,
            unavailable: None,
            retry: None,
            queued: None,
            awaiting_reload: false,
            note: None,
            dismissed_role_problem: None,
            template_suggestion: None,
            suggestions: None,
            macro_listing: MacroListing::default(),
            mentions: None,
            who_speaks_next: WhoSpeaksNext::Hidden,
            drawer_scroll: ScrollHandle::new(),
            chat_top: Rc::default(),
            card_top: Rc::default(),
            editing: None,
            held_edit: None,
            composer_edit: None,
            held_composer_edit: None,
            composer,
            send_with_enter: true,
            chat_width: ChatWidth::default(),
            action_focus: cx.focus_handle(),
            chips: cx.new(ComposerChips::new),
            active_entries: HashMap::new(),
            focus_handle: cx.focus_handle(),
            message_focus: Vec::new(),
            portrait_focus: Vec::new(),
            chip_focus: Vec::new(),
            viewer: None,
            scroll: ScrollHandle::new(),
            follow: AutoFollow::new(),
            hovered_prompt: None,
            tokenizer_state: TokenizerState::default(),
            last_drop: 0,
            prompt_tokens: None,
            context_limit: None,
            count_task: None,
            session_write: None,
            prompt_reads: PromptReads::new(),
            file_drag_over_composer: false,
            paste_offer: None,
            paste_lookups: 0,
            running_lookups: Arc::default(),
            paste_focus: cx.focus_handle().tab_stop(true),
            paste_row_focus: cx.focus_handle(),
            attachments: PendingAttachments::default(),
            files: FilesConfig::default(),
            _subscriptions: vec![subscription, rows_changed],
        }
    }

    /// Makes every request from now on wait for `write`, a change to the sessions, before it
    /// reads the session.
    pub(crate) fn wait_for_session_write(&mut self, write: PendingWrite) {
        self.session_write = Some(write);
    }

    /// The chips of the composer footer.
    pub fn chips(&self) -> &Entity<ComposerChips> {
        &self.chips
    }

    /// Opens a chip's menu, or says under the messages why the chip is disabled.
    pub fn open_chip_menu(&mut self, kind: ChipKind, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self
            .chips
            .update(cx, |chips, cx| chips.open_menu(kind, window, cx));
        if let Err(reason) = opened {
            self.show_note(reason, cx);
        }
    }

    /// Changes how messages are shown. A session already shown keeps its text until it is shown
    /// again.
    pub fn set_display(&mut self, display: Arc<DisplaySettings>, cx: &mut Context<Self>) {
        self.display = display;
        cx.notify();
    }

    /// Shows messages the way the turn just started reads `config.toml`, and tells the owner.
    fn adopt_turn_display(&mut self, display: Arc<DisplaySettings>, cx: &mut Context<Self>) {
        self.set_display(display, cx);
        cx.emit(ChatViewEvent::DisplayRead);
    }

    /// How messages are shown now.
    pub(crate) fn display(&self) -> Arc<DisplaySettings> {
        self.display.clone()
    }

    pub fn shown(&self) -> Option<&ShownSession> {
        self.shown.as_ref()
    }

    /// The messages on screen, in order, not counting the reply still streaming.
    pub fn messages(&self) -> &[ChatMessage] {
        self.shown.as_ref().map_or(&[], |shown| &shown.messages)
    }

    /// The reply as received so far, while one is streaming, or as it arrived when it could not
    /// be stored.
    pub fn draft(&self) -> Option<&str> {
        self.draft.as_deref()
    }

    /// Whether the reply on screen arrived but could not be stored.
    pub fn is_draft_unsaved(&self) -> bool {
        self.unsaved_reply.is_some()
    }

    /// Whether Save can store the unsaved reply now: neither a save nor condensing is running.
    fn can_save_unsaved_reply(&self) -> bool {
        self.reply_save.is_none() && self.condensing.is_none()
    }

    /// Stores the reply that arrived but could not be stored, as it arrived, off the foreground.
    /// Once it is stored the owner shows it with the session; a reply that still cannot be
    /// stored stays on screen and says why. Nothing is saved while condensing runs, which may
    /// store a Summary on the same branch; Save is disabled until it ends.
    pub fn save_unsaved_reply(&mut self, cx: &mut Context<Self>) {
        if !self.can_save_unsaved_reply() {
            return;
        }
        let (Some(reply), Some(connection)) = (self.unsaved_reply.clone(), self.connection.clone())
        else {
            return;
        };
        let saving = reply.clone();
        let saved = tokio_bridge::spawn_blocking(cx, move || {
            let context = connection.read_context()?;
            chat::store_unsaved_reply(&context, &saving)
        });
        self.reply_save = Some(cx.spawn(async move |this, cx| {
            let saved = match saved.await {
                Ok(saved) => saved.map_err(anyhow::Error::from),
                Err(error) => Err(anyhow::Error::from(error)),
            };
            this.update(cx, |view, cx| view.finish_reply_save(&reply, saved, cx))
                .ok();
        }));
        cx.notify();
    }

    fn finish_reply_save(
        &mut self,
        reply: &UnsavedReply,
        saved: anyhow::Result<NodeId>,
        cx: &mut Context<Self>,
    ) {
        self.reply_save = None;
        let still_shown = self.unsaved_reply.as_ref() == Some(reply);
        match saved {
            Ok(_) if still_shown => {
                self.forget_draft();
                self.error = None;
                self.retry = None;
                cx.emit(ChatViewEvent::Settled);
            }
            Ok(_) => cx.emit(ChatViewEvent::Settled),
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "chat_view.save_unsaved_reply");
                if still_shown {
                    self.error = Some(format!("The reply could not be saved: {error:#}").into());
                }
            }
        }
        cx.notify();
    }

    /// The model's thinking received so far in the current reply, shown collapsed above it.
    pub fn reasoning(&self) -> &str {
        &self.reasoning
    }

    pub fn is_generating(&self) -> bool {
        self.generation.is_some()
    }

    /// Why the last send failed, as shown under the messages.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Why sending is unavailable, shown under the messages until the settings load.
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }

    /// Whether the error shown offers a retry of the reply.
    pub fn can_retry(&self) -> bool {
        self.retry.is_some()
    }

    /// What the editor holds, while a message is open in it.
    pub fn editor_text(&self, cx: &gpui::App) -> Option<String> {
        self.editing
            .as_ref()
            .map(|editing| editing.state.read(cx).value().to_string())
    }

    /// Whether a message is open in the editor.
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// The tokens of the prompt that sending what is composed would build, once counted.
    pub fn prompt_tokens(&self) -> Option<usize> {
        self.prompt_tokens
    }

    /// What the last slash command told the user, as shown under the messages.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Whether message row `index` itself has the keyboard focus.
    pub fn message_focused(&self, index: usize, window: &Window) -> bool {
        self.message_focus
            .get(index)
            .is_some_and(|focus| focus.is_focused(window))
    }

    /// Whether the portrait of row `index` has the keyboard focus.
    pub fn portrait_focused(&self, index: usize, window: &Window) -> bool {
        self.portrait_focus
            .get(index)
            .is_some_and(|focus| focus.is_focused(window))
    }

    pub fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }

    pub fn composer_text(&self, cx: &gpui::App) -> String {
        self.composer.read(cx).value().to_string()
    }

    /// The text of message row `index` as its markdown renders it: the markup is gone and what it
    /// stands for (headings, list items, quotes, code) is laid out as text. `None` when there is
    /// no such row or it has not been drawn yet.
    pub fn rendered_text(&self, index: usize, cx: &gpui::App) -> Option<String> {
        if self.raw_state(index).is_some() {
            return None;
        }
        self.bodies
            .get(index)
            .map(|body| body.state.read(cx).rendered_text().as_str().to_owned())
    }

    /// The text of message row `index` as it is stored, while the row shows that instead of the
    /// rendered message.
    pub fn raw_text(&self, index: usize, cx: &gpui::App) -> Option<String> {
        self.raw_state(index)
            .map(|state| state.read(cx).value().to_string())
    }

    /// Whether the reasoning of message row `index` is expanded.
    pub fn is_reasoning_open(&self, index: usize) -> bool {
        self.messages()
            .get(index)
            .and_then(|message| message.node_id)
            .is_some_and(|node_id| {
                self.reasoning_choices
                    .get(&node_id)
                    .copied()
                    .unwrap_or(self.show_thinking)
            })
    }

    fn is_draft_reasoning_open(&self) -> bool {
        self.draft_reasoning_choice.unwrap_or(self.show_thinking)
    }

    /// The text of the toggle over the reasoning of row `index`, when it has reasoning. The row
    /// after the last message is the reply streaming in.
    pub fn reasoning_label(&self, index: usize) -> Option<String> {
        match self.messages().get(index) {
            Some(message) => message
                .reasoning
                .as_ref()
                .map(|_| thought_label(message.thought_seconds)),
            None => self
                .draft_shown
                .as_ref()
                .filter(|_| index == self.messages().len())
                .and_then(|draft| draft.reasoning.as_ref())
                .map(|_| self.draft_reasoning_label()),
        }
    }

    fn draft_reasoning_label(&self) -> String {
        match self.draft_reasoning {
            DraftReasoning::Thinking => "Thinking".to_owned(),
            DraftReasoning::Finished { seconds } => thought_label(seconds),
        }
    }

    fn raw_state(&self, index: usize) -> Option<&Entity<TextareaState>> {
        self.messages()
            .get(index)
            .and_then(|message| message.node_id)
            .and_then(|node_id| self.raw.get(&node_id))
    }

    /// The header of row `index`. The row after the last message is the reply streaming in,
    /// while there is one.
    pub fn message_header(&self, index: usize, cx: &App) -> Option<MessageHeader> {
        let (role, speaker, sent_at) = match self.messages().get(index) {
            Some(message) => (
                message.role,
                message.speaker.as_ref(),
                Some(message.sent_at.clone()),
            ),
            None if self.draft.is_some() && index == self.messages().len() => (
                Role::Assistant,
                self.draft_speaker.as_ref().map(|speaker| &speaker.id),
                None,
            ),
            None => return None,
        };
        let nobody = MessageAuthors::default();
        let authors = self.shown.as_ref().map_or(&nobody, |shown| &shown.authors);
        let author = authors.author(role, speaker);
        let picture = author
            .portrait
            .and_then(|portrait| self.chips.read(cx).picture(&portrait.into()).cloned());
        let name_colour = speaker
            .filter(|_| role == Role::Assistant)
            .and_then(|speaker| authors.cast_position(speaker))
            .map(|position| speaker_colour(position, cx));
        Some(MessageHeader {
            name: author.name.to_owned(),
            sent_at,
            picture,
            name_colour,
        })
    }

    /// [`ChatView::rendered_text`] of the reply streaming in, while there is one.
    pub fn rendered_draft_text(&self, cx: &gpui::App) -> Option<String> {
        self.draft.is_some().then(|| {
            self.draft_body
                .state
                .read(cx)
                .rendered_text()
                .as_str()
                .to_owned()
        })
    }

    /// Whether the list follows new text.
    pub fn is_following(&self) -> bool {
        self.follow.following()
    }

    /// Whether the list is scrolled to its end.
    pub fn is_at_bottom(&self) -> bool {
        at_bottom(
            self.scroll.offset().y.as_f32(),
            self.scroll.max_offset().y.as_f32(),
        )
    }

    /// Where replies are requested from. Without one nothing can be sent.
    pub fn connect(&mut self, connection: Option<ChatConnection>, cx: &mut Context<Self>) {
        self.connection = connection;
        self.unavailable = None;
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Takes the connection away and shows `reason` under the messages until the next
    /// [`ChatView::connect`].
    pub fn disconnect(&mut self, reason: String, cx: &mut Context<Self>) {
        self.connection = None;
        self.unavailable = Some(reason.into());
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Lets the next count ask the tokenizer again, for when the connection's counter is
    /// replaced.
    pub(crate) fn forget_tokenizer_failure(&mut self) {
        self.tokenizer_state = TokenizerState::default();
    }

    /// Counts by estimate until [`ChatView::forget_tokenizer_failure`], for when the server could
    /// not be probed for a counter.
    pub(crate) fn tokenizer_failed(&mut self) {
        self.tokenizer_state = TokenizerState::Failed;
    }

    /// Shows the open session, or none. Showing a different session than before ends a
    /// generation in progress, which keeps what it had received. Showing the same session while
    /// a request is pending keeps the messages that request shows, which are not all stored yet.
    /// A request queued behind a generation that has ended starts once this shows what it
    /// stored.
    pub fn show(
        &mut self,
        shown: Option<ShownSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reloaded = self.end_awaited_reload();
        let same_session = self.shown.as_ref().map(|s| &s.id) == shown.as_ref().map(|s| &s.id);
        let shown = match (shown, self.shown.take()) {
            (Some(mut incoming), Some(current)) if same_session && self.generation.is_some() => {
                incoming.messages = current.messages;
                if let Some(speaker) = &self.draft_speaker {
                    incoming
                        .authors
                        .add_speaker(speaker.id.clone(), speaker.name.clone());
                }
                Some(incoming)
            }
            (incoming, _) => incoming,
        };
        let role_problem = shown.as_ref().and_then(|s| s.role_problem.as_ref());
        if !same_session || role_problem != self.dismissed_role_problem.as_ref() {
            self.dismissed_role_problem = None;
        }
        if !same_session {
            self.abandon_composer_edit(window, cx);
            self.end_paste_offer(window, cx);
            self.abandon_generation();
            self.show_chain_turn(ChainTurn::Idle, cx);
            self.forget_condensing();
            self.error = None;
            self.retry = None;
            self.note = None;
            self.who_speaks_next = WhoSpeaksNext::Hidden;
            self.message_focus.clear();
            self.portrait_focus.clear();
            self.chip_focus.clear();
            self.editing = None;
            self.held_edit = None;
            self.raw.clear();
            self.expanded_summaries.clear();
            self.cut_summaries.clear();
            self.reasoning_choices.clear();
            self.hovered_row = None;
            self.copy_feedback = None;
            self.chips.update(cx, |chips, cx| chips.dismiss_menu(cx));
            self.follow.resume();
            self.last_drop = 0;
            self.prompt_tokens = None;
            self.context_limit = None;
        }
        self.shown = shown;
        if !same_session {
            self.show_active_entries(cx);
        }
        self.sync_placeholder(cx);
        let editing_is_shown = self.editing.as_ref().is_none_or(|editing| {
            self.messages()
                .iter()
                .any(|message| message.node_id == Some(editing.node_id))
        });
        if !editing_is_shown {
            self.editing = None;
            self.held_edit = None;
        }
        let composer_edit_is_shown = self.composer_edit_node().is_none_or(|node_id| {
            self.messages()
                .iter()
                .any(|message| message.node_id == Some(node_id))
        });
        if !composer_edit_is_shown {
            self.abandon_composer_edit(window, cx);
        }
        self.recount_prompt(cx);
        cx.notify();
        if reloaded && let Some(request) = self.queued.take() {
            self.start(request, window, cx);
        }
    }

    /// Ends the wait for the owner to show what a generation stored, dropping the reply shown as
    /// it streamed unless it could not be stored. Returns whether there was such a wait.
    fn end_awaited_reload(&mut self) -> bool {
        let awaited = std::mem::take(&mut self.awaiting_reload);
        if awaited && self.unsaved_reply.is_none() {
            self.forget_draft();
        }
        awaited
    }

    /// Stops waiting for the owner to show what a generation stored, because the owner could not
    /// read it, and starts a request queued behind the generation.
    pub fn reload_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.end_awaited_reload()
            && let Some(request) = self.queued.take()
        {
            self.start(request, window, cx);
        }
        cx.notify();
    }

    /// Shows `message` under the messages, as the failure of something the user did that never
    /// reached the model.
    pub fn show_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        self.retry = None;
        cx.notify();
    }

    fn abandon_generation(&mut self) {
        self.generation = None;
        self.queued = None;
        self.forget_draft();
    }

    fn forget_draft(&mut self) {
        self.draft = None;
        self.draft_speaker = None;
        self.unsaved_reply = None;
        self.reasoning.clear();
        self.draft_reasoning = DraftReasoning::Thinking;
    }

    /// Shows `message` under the messages as the answer to a slash command.
    pub fn show_note(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(message.into());
        cx.notify();
    }

    /// Acts on what is in the composer: a command is handed to the owner, an unknown one, or
    /// `/next` given a name in a group, is refused with its text kept for fixing, anything else is
    /// sent as a message. A command the open chat cannot run, such as `/next` outside a group, is
    /// handed on and refused by its own handler, which clears the composer as every command
    /// run does.
    fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        match commands::parse_input(&text) {
            Input::Message(body) => {
                let mention = self.draft_mention(&text, body, cx);
                self.send_message(body.to_owned(), mention, window, cx);
            }
            Input::Command { .. } if self.composer_edit.is_some() => {
                self.forget_command_listing();
                self.show_note(COMMANDS_WHILE_EDITING, cx);
            }
            Input::Command { command, args }
                if matches!(slash_commands::action_for(command), Some(Action::Macro))
                    && !args.is_empty() =>
            {
                cx.emit(ChatViewEvent::RunMacro(text));
            }
            Input::Command { command, args }
                if slash_commands::group_only(command)
                    && !args.is_empty()
                    && self.answerer() == Answerer::Cast =>
            {
                self.forget_command_listing();
                self.show_note(steering::NEXT_TAKES_NO_NAME, cx);
            }
            Input::Command { command, .. } => {
                self.clear_composer(window, cx);
                cx.emit(ChatViewEvent::Command(command));
            }
            Input::Unknown { name } => {
                self.forget_command_listing();
                self.show_note(format!("Unknown command {name}"), cx);
            }
        }
    }

    fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Setting the value is no change the draft reports.
        self.end_paste_offer(window, cx);
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.forget_command_listing();
        self.mentions = None;
        self.note = None;
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Sends `text`, which is stored as given, when a reply can be asked for and no attached
    /// file is still being read. During an edit the text and files are the edited message's
    /// new version, and the draft the edit set aside comes back. A `mention` chip in the draft
    /// makes the send a forced turn of its member, which posts nothing when the chip is all the
    /// text there is; the files attached then stay in the composer.
    fn send_message(
        &mut self,
        text: String,
        mention: Option<mention_drawer::DraftMention>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.generation.is_some()
            || self.attachments.is_reading()
            || self.awaiting_reload
            || self.shown.is_none()
            || self.connection.is_none()
            || self.character_deleted(cx)
        {
            return;
        }
        let request = match (self.composer_edit_node(), mention) {
            (Some(node_id), _) => {
                let attachments = self.attachments.take();
                self.end_composer_edit(window, cx);
                Request::EditUser {
                    node_id,
                    text,
                    attachments,
                }
            }
            (None, Some(mention)) => {
                let message = mention.posts.then(|| ForcedMessage {
                    text,
                    attachments: self.attachments.take(),
                    mention: mention.range,
                });
                self.clear_composer(window, cx);
                Request::Forced {
                    speaker: mention.speaker,
                    message,
                }
            }
            (None, None) => {
                let attachments = self.attachments.take();
                self.clear_composer(window, cx);
                Request::Send { text, attachments }
            }
        };
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        self.start(request, window, cx);
        self.reopen_held_composer_edit(window, cx);
    }

    /// Asks again for the last reply, or for the answer to the last message when it has none
    /// (the /retry command).
    pub fn retry_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = match self.messages().last() {
            Some(ChatMessage {
                role: Role::Assistant,
                node_id: Some(node_id),
                ..
            }) => Request::RetryReply(*node_id),
            Some(ChatMessage {
                role: Role::User, ..
            }) => Request::Retry,
            _ => {
                self.show_note("There is no reply to retry.", cx);
                return;
            }
        };
        if self.connection.is_none() {
            self.show_note("The app is not connected, so nothing can be retried.", cx);
            return;
        }
        self.begin(request, window, cx);
    }

    /// Who answers in the open session: its group's cast, or one reply.
    fn answerer(&self) -> Answerer {
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.speaker_mode.is_some())
        {
            Answerer::Cast
        } else {
            Answerer::Solo
        }
    }

    /// The member who wrote the group reply that `request` retries or continues, as its reply row
    /// is headed until the chain announces the speaker. `None` for any other request, outside a
    /// group, and for a reply that records no speaker.
    fn regenerated_speaker(&self, request: &Request, answerer: Answerer) -> Option<DraftSpeaker> {
        if answerer != Answerer::Cast {
            return None;
        }
        let shown = self.shown.as_ref()?;
        let regenerated = match request {
            Request::RetryReply(node_id) => shown
                .messages
                .iter()
                .find(|message| message.node_id == Some(*node_id)),
            Request::Continue => shown
                .messages
                .last()
                .filter(|message| message.role == Role::Assistant),
            _ => None,
        }?;
        let id = regenerated.speaker.clone()?;
        let name = shown
            .authors
            .author(Role::Assistant, Some(&id))
            .name
            .to_owned();
        Some(DraftSpeaker { id, name })
    }

    /// Whether every character of the open session is a deleted character, which leaves it
    /// unable to ask for a reply until another character is chosen.
    pub(super) fn character_deleted(&self, cx: &App) -> bool {
        self.chips
            .read(cx)
            .chosen()
            .is_some_and(|chosen| chosen.deleted)
    }

    /// Extends the current reply as a new branch (the /continue command).
    pub fn continue_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .messages()
            .last()
            .is_some_and(|message| message.role == Role::Assistant)
        {
            self.show_note("There is no assistant reply to continue.", cx);
        } else if self.connection.is_none() {
            self.show_note(
                "The app is not connected, so the reply cannot be continued.",
                cx,
            );
        } else {
            self.begin(Request::Continue, window, cx);
        }
    }

    /// Asks again for the reply that failed, without sending its message twice.
    pub fn retry_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self
            .retry
            .clone()
            .filter(|_| self.generation.is_none() && !self.awaiting_reload)
        else {
            return;
        };
        self.start(request, window, cx);
    }

    /// Runs `request`, after stopping the generation in progress, which keeps what it had
    /// received as a branch.
    fn begin(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation.is_some() {
            self.queued = Some(request);
            self.stop_generation(cx);
        } else if self.awaiting_reload {
            self.queued = Some(request);
        } else {
            self.start(request, window, cx);
        }
    }

    /// Shows what the request will leave on screen before it is stored: the messages it replaces
    /// are gone, and a message that was sent or edited is shown as it will be once stored.
    fn show_pending(&mut self, request: &Request) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        let display = &self.display;
        let cut_before = |messages: &mut Vec<ChatMessage>, node_id: NodeId| {
            if let Some(position) = messages
                .iter()
                .position(|message| message.node_id == Some(node_id))
            {
                messages.truncate(position);
            }
        };
        match request {
            Request::Continue => {
                if shown
                    .messages
                    .last()
                    .is_some_and(|message| message.role == Role::Assistant)
                    && let Some(original) = shown.messages.pop()
                {
                    self.draft = Some(original.stored_text);
                }
            }
            Request::Send { text, attachments }
            | Request::Forced {
                message:
                    Some(ForcedMessage {
                        text, attachments, ..
                    }),
                ..
            } => {
                let names = shown.authors.role_names(Role::User, None);
                let mut pending = ChatMessage::pending(Role::User, text, display, names.as_ref());
                pending.attachments = attachments.iter().map(AttachedFile::of).collect();
                shown.messages.push(pending);
            }
            Request::RetryReply(node_id) => cut_before(&mut shown.messages, *node_id),
            Request::EditUser {
                node_id,
                text,
                attachments,
            } => {
                cut_before(&mut shown.messages, *node_id);
                let names = shown.authors.role_names(Role::User, None);
                let mut pending = ChatMessage::pending(Role::User, text, display, names.as_ref());
                pending.attachments = attachments.iter().map(AttachedFile::of).collect();
                shown.messages.push(pending);
            }
            Request::Retry
            | Request::Next
            | Request::Forced { message: None, .. }
            | Request::Edit { .. } => {}
        }
    }

    fn start(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        if request.generates() && self.character_deleted(cx) {
            self.show_note(dock::CHARACTER_DELETED, cx);
            return;
        }
        let (Some(shown), Some(connection)) = (&self.shown, self.connection.clone()) else {
            return;
        };
        let session_id = shown.id.clone();
        let before = shown.messages.clone();
        let answerer = self.answerer();
        self.error = None;
        self.retry = None;
        self.note = None;
        self.who_speaks_next = WhoSpeaksNext::Hidden;
        self.forget_draft();
        // A chain's reply row appears once its speaker is known.
        self.draft =
            (request.generates() && request.chain_start(answerer).is_none()).then(String::new);
        self.draft_speaker = self.regenerated_speaker(&request, answerer);
        if answerer == Answerer::Cast && request.generates() {
            self.show_chain_turn(ChainTurn::Running { speaking: None }, cx);
        }
        self.draft_reasoning_choice = None;
        self.follow.resume();
        if self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.composer_focus(cx), cx);
        }
        self.show_pending(&request);

        let stop = StopHandle::default();
        let sent = request.clone();
        let blocking_stop = stop.clone();
        let session_write = self.session_write.clone();
        let work = move || {
            if let Some(write) = session_write {
                write.wait();
            }
            let context = connection.read_context()?;
            let display = Arc::new(DisplaySettings::of_turn(&context));
            run_request(&context, &session_id, &sent, answerer, blocking_stop)
                .map(|started| (display, started))
        };
        // Every request waits for condensing: both store messages, so they never run side by
        // side, and a reply then carries the summary. A request that asks for a reply condenses
        // first when it finds condensing due. One that finds condensing already running waits
        // for it and then checks again, since that run did not count what the request stores.
        let mut condense_after_wait = None;
        if let Some(target) = request.condensing_target() {
            if self.condensing.is_some() {
                condense_after_wait = Some(target);
            } else {
                self.start_condensing_request(target, cx);
            }
        }
        let released = self.condensing_released();
        let awaits_condensing = released.is_some();
        let made = request.clone();
        let events = cx.spawn_in(window, async move |this, cx| {
            if let Some(mut released) = released {
                // Nothing is ever sent: this ends with an error once condensing has ended.
                released.changed().await.ok();
                let Ok(released) = this.update(cx, |view, cx| view.condense_after_wait(cx)) else {
                    return;
                };
                if let Some(mut released) = released {
                    released.changed().await.ok();
                }
            }
            let Ok(started) = this.update(cx, |view, cx| {
                if let Some(generation) = view.generation.as_mut() {
                    generation.awaits_condensing = false;
                }
                tokio_bridge::spawn_blocking(cx, work)
            }) else {
                return;
            };
            let started = started.await.map_err(anyhow::Error::from).flatten();
            let started = started.map(|(display, started)| {
                this.update(cx, |view, cx| view.adopt_turn_display(display, cx))
                    .ok();
                started
            });
            let mut generation = match started {
                Ok(Started::Generating(generation)) => generation,
                Ok(Started::Chain(mut chain)) => {
                    while let Some(event) = chain.events.recv().await {
                        let applied = this.update(cx, |view, cx| view.apply_chain(event, cx));
                        if applied.is_err() {
                            return;
                        }
                    }
                    this.update(cx, |view, cx| view.ended_without_result(cx))
                        .ok();
                    return;
                }
                Ok(Started::Stored) => {
                    this.update(cx, |view, cx| {
                        view.forget_fixed_summary_failure(&made);
                        view.finish_generation(cx);
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    this.update_in(cx, |view, window, cx| {
                        view.request_refused(&made, format!("{error:#}"), window, cx);
                    })
                    .ok();
                    return;
                }
            };
            while let Some(event) = generation.events.recv().await {
                let applied = this.update(cx, |view, cx| view.apply(event, cx));
                if applied.is_err() {
                    return;
                }
            }
            this.update(cx, |view, cx| view.ended_without_result(cx))
                .ok();
        });
        let tick = request.generates().then(|| Self::tick_status(cx));
        self.generation = Some(ActiveGeneration {
            stop,
            request,
            before,
            started_at: cx.background_executor().now(),
            awaits_condensing,
            chain_replies: 0,
            condense_after_wait,
            _events: events,
            _tick: tick,
        });
        cx.notify();
    }

    /// Redraws the view every [`STATUS_TICK`] for as long as the task is kept.
    fn tick_status(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STATUS_TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
    }

    /// Ends the generation in progress; the partial reply is kept as a branch. A request still
    /// waiting for condensing cancels the condensing instead, and then goes out.
    pub fn stop_generation(&mut self, cx: &mut Context<Self>) {
        let Some(generation) = self.generation.as_ref() else {
            return;
        };
        if generation.awaits_condensing {
            self.cancel_condensing();
            if let Some(generation) = self.generation.as_mut() {
                generation.condense_after_wait = None;
            }
        } else {
            generation.stop.stop();
        }
        cx.notify();
    }

    /// The request never reached storage, so there is no stored message to retry. The messages
    /// are shown as they were before the request, a message that was not stored goes back to
    /// the composer with its attachments (to the draft set aside, during an edit), an edited
    /// user message back to the composer as an edit, and an edited reply or Summary back to its
    /// row's editor, instead of being lost. While another edit is open where it would go back to,
    /// it waits for that one to be closed.
    fn request_refused(
        &mut self,
        request: &Request,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(shown), Some(generation)) = (self.shown.as_mut(), self.generation.as_mut()) {
            shown.messages = std::mem::take(&mut generation.before);
        }
        match request {
            Request::Send { text, attachments } => {
                self.return_refused_send(text, attachments, None, window, cx);
            }
            Request::Forced {
                speaker,
                message: Some(message),
            } => {
                let chip = Some((speaker, message.mention.clone()));
                self.return_refused_send(&message.text, &message.attachments, chip, window, cx);
            }
            Request::EditUser {
                node_id,
                text,
                attachments,
            } => {
                let held = HeldComposerEdit {
                    node_id: *node_id,
                    text: text.clone(),
                    attachments: attachments.clone(),
                };
                self.return_refused_composer_edit(held, window, cx);
            }
            Request::Edit {
                node_id,
                role,
                original,
                text,
            } => {
                let held = HeldEdit {
                    node_id: *node_id,
                    role: *role,
                    original: original.clone(),
                    text: text.clone(),
                };
                self.return_refused_row_edit(held, window, cx);
            }
            Request::Retry
            | Request::Continue
            | Request::RetryReply(_)
            | Request::Next
            | Request::Forced { message: None, .. } => {}
        }
        self.error = Some(message.into());
        self.finish_generation(cx);
    }

    /// Puts a refused message back in the composer with its files, ahead of those attached
    /// meanwhile, or in the draft an open edit set aside. Its text goes back only where the
    /// draft is empty, so nothing typed meanwhile is lost, with the mention `chip` of a forced
    /// turn, its member and where its name is, as it was typed. A chip that cannot be placed
    /// again is reported under the messages, and its name goes back as plain text.
    fn return_refused_send(
        &mut self,
        text: &str,
        attachments: &[Attachment],
        chip: Option<(&CharacterId, std::ops::Range<usize>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let per_message_bytes = self.files.per_message_bytes;
        if let Some(edit) = self.composer_edit.as_mut() {
            edit.take_back_send(
                text,
                attachments.to_vec(),
                || cx.focus_handle().tab_stop(true),
                per_message_bytes,
            );
            return;
        }
        if self.composer.read(cx).value().is_empty() {
            let content = mention_drawer::with_chip(text, chip).unwrap_or_else(|error| {
                tracing::warn!(error = %error_chain(&error), "chat_view.mention_chip_restore");
                self.show_note(
                    format!("The mention could not be restored: {}", error_chain(&error)),
                    cx,
                );
                InputContent::new(text.to_owned())
            });
            self.composer
                .update(cx, |composer, cx| composer.set_value(content, window, cx));
            self.draft_changed(cx);
        }
        self.attachments.restore(
            attachments.to_vec(),
            || cx.focus_handle().tab_stop(true),
            per_message_bytes,
        );
    }

    /// Opens a refused user-message edit in the composer again, or holds it until the edit open
    /// there ends.
    fn return_refused_composer_edit(
        &mut self,
        held: HeldComposerEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_edit.is_none() {
            self.reopen_composer_edit(held, window, cx);
        } else {
            self.held_composer_edit = Some(held);
        }
    }

    /// Opens a refused reply or Summary edit in its row's editor again, or holds it until the
    /// message open there is closed.
    fn return_refused_row_edit(
        &mut self,
        held: HeldEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_none() {
            self.show_editor(
                held.node_id,
                held.role,
                held.original,
                held.text,
                window,
                cx,
            );
        } else {
            self.held_edit = Some(held);
        }
    }

    /// What answers again the message of the generation in progress, for when it fails.
    fn retry_of_current(&self) -> Option<Request> {
        self.generation
            .as_ref()
            .map(|generation| generation.request.after_failure())
    }

    fn apply(&mut self, event: ChatEvent, cx: &mut Context<Self>) {
        match event {
            ChatEvent::PromptSent { activations } => {
                if let Some(shown) = &self.shown {
                    self.active_entries.insert(shown.id.clone(), activations);
                    self.show_active_entries(cx);
                }
            }
            ChatEvent::Token(text) => {
                self.draft.get_or_insert_with(String::new).push_str(&text);
                cx.notify();
            }
            ChatEvent::ReasoningToken(text) => {
                self.reasoning.push_str(&text);
                cx.notify();
            }
            ChatEvent::ReasoningFinished { seconds } => {
                self.draft_reasoning = DraftReasoning::Finished { seconds };
                cx.notify();
            }
            ChatEvent::Finished { .. } => self.replies_complete(cx),
            ChatEvent::Stopped { .. } => self.finish_generation(cx),
            ChatEvent::Failed {
                url,
                status,
                body_excerpt,
            } => self.generation_failed(describe_failure(&url, status, &body_excerpt), cx),
            ChatEvent::EmptyReply => self.generation_failed(EMPTY_REPLY, cx),
            ChatEvent::ReplyRemovedByRules => self.generation_failed(REPLY_REMOVED_BY_RULES, cx),
            ChatEvent::StorageFailed { message, reply } => {
                self.reply_not_saved(&message, Some(reply), cx);
            }
        }
    }

    /// Follows a group's turn chain: each reply streams under its speaker, is kept on screen
    /// once stored, and the chain's end is reported as a solo reply's would be.
    fn apply_chain(&mut self, event: ChainEvent, cx: &mut Context<Self>) {
        match event {
            ChainEvent::SpeakerStarted { speaker, name } => self.speaker_started(speaker, name, cx),
            ChainEvent::Reply(event) => self.apply(event, cx),
            ChainEvent::ReplyFinished { node_id } => self.reply_stored(node_id, cx),
            ChainEvent::Ended(end) => self.chain_ended(end, cx),
        }
    }

    fn speaker_started(&mut self, speaker: CharacterId, name: String, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.as_mut() {
            shown.authors.add_speaker(speaker.clone(), name.clone());
        }
        // A continued reply streams after its stored text.
        self.draft.get_or_insert_with(String::new);
        self.reasoning.clear();
        self.draft_reasoning = DraftReasoning::Thinking;
        self.draft_reasoning_choice = None;
        self.draft_speaker = Some(DraftSpeaker {
            id: speaker.clone(),
            name,
        });
        self.show_chain_turn(
            ChainTurn::Running {
                speaking: Some(speaker),
            },
            cx,
        );
        cx.notify();
    }

    fn show_chain_turn(&self, turn: ChainTurn, cx: &mut Context<Self>) {
        self.chips
            .update(cx, |chips, cx| chips.show_chain_turn(turn, cx));
    }

    /// Shows the reply streaming in as the message stored as `node_id`, as it streamed, until
    /// the chain has ended and the session is shown as stored.
    fn reply_stored(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        if let Some(generation) = self.generation.as_mut() {
            generation.chain_replies += 1;
        }
        let Some(draft) = self.draft.take() else {
            return;
        };
        let speaker = self.draft_speaker.take().map(|speaker| speaker.id);
        self.show_chain_turn(ChainTurn::Running { speaking: None }, cx);
        let names = self
            .shown
            .as_ref()
            .and_then(|shown| shown.authors.role_names(Role::Assistant, speaker.as_ref()));
        let reply = self
            .display
            .shown_draft(names.as_ref(), &self.reasoning, &draft);
        let thought_seconds = match self.draft_reasoning {
            DraftReasoning::Finished { seconds } => seconds,
            DraftReasoning::Thinking => None,
        };
        if let Some(open) = self.draft_reasoning_choice.take() {
            self.reasoning_choices.insert(node_id, open);
        }
        self.reasoning.clear();
        self.draft_reasoning = DraftReasoning::Thinking;
        if let Some(shown) = self.shown.as_mut() {
            shown.messages.push(ChatMessage {
                node_id: Some(node_id),
                role: Role::Assistant,
                speaker,
                sent_at: sent_label(&now_iso8601()),
                text: reply.text,
                matched_display_rules: reply.matched_display_rules,
                reasoning: reply.reasoning,
                thought_seconds,
                stored_text: draft,
                sibling_index: 0,
                sibling_count: 1,
                attachments: Vec::new(),
            });
        }
        cx.notify();
    }

    fn chain_ended(&mut self, end: ChainEnd, cx: &mut Context<Self>) {
        self.show_chain_turn(ChainTurn::Idle, cx);
        self.ask_who_speaks_after(&end);
        match end {
            ChainEnd::HandedBack
            | ChainEnd::NoMemberEligible
            | ChainEnd::TurnCap
            | ChainEnd::TimeBudgetSpent => self.replies_complete(cx),
            ChainEnd::Stopped { .. } => self.finish_generation(cx),
            ChainEnd::StreamError {
                url,
                status,
                body_excerpt,
            } => self.generation_failed(describe_failure(&url, status, &body_excerpt), cx),
            ChainEnd::EmptyReply => self.generation_failed(EMPTY_REPLY, cx),
            ChainEnd::ReplyRemovedByRules => self.generation_failed(REPLY_REMOVED_BY_RULES, cx),
            ChainEnd::Unreadable { message } => {
                self.generation_failed(format!("The chat could not be read: {message}"), cx);
            }
            ChainEnd::StorageFailed { message, reply } => {
                self.reply_not_saved(&message, reply.map(|reply| *reply), cx);
            }
        }
    }

    /// Every reply asked for is stored: condensing runs if it is due.
    fn replies_complete(&mut self, cx: &mut Context<Self>) {
        self.finish_generation(cx);
        self.start_condensing(None, Vec::new(), cx);
    }

    /// Storage failed with `message`. A `reply` that arrived stays on screen, marked unsaved,
    /// with a Save that stores it.
    fn reply_not_saved(
        &mut self,
        message: &str,
        reply: Option<UnsavedReply>,
        cx: &mut Context<Self>,
    ) {
        self.unsaved_reply = reply.filter(|_| self.draft.is_some());
        self.generation_failed(format!("The reply could not be saved: {message}"), cx);
    }

    /// Gives the World books chip the Active entries of the shown session's last prompt sent.
    fn show_active_entries(&mut self, cx: &mut Context<Self>) {
        let active = self
            .shown
            .as_ref()
            .and_then(|shown| self.active_entries.get(&shown.id))
            .cloned()
            .unwrap_or_default();
        self.chips
            .update(cx, |chips, cx| chips.show_active_entries(active, cx));
    }

    /// Forgets the Active entries of every session but the `listed` ones, which are all that
    /// remain stored.
    pub(crate) fn forget_active_entries_except(&mut self, listed: &[&str]) {
        self.active_entries
            .retain(|session, _| listed.contains(&session.as_str()));
    }

    fn ended_without_result(&mut self, cx: &mut Context<Self>) {
        self.show_chain_turn(ChainTurn::Idle, cx);
        if self.generation.is_some() {
            self.generation_failed("The reply ended without a result.", cx);
        }
    }

    fn generation_failed(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        self.retry = self.retry_of_current();
        self.finish_generation(cx);
    }

    /// Ends the generation and asks the owner to show what it stored, keeping the reply on
    /// screen until it does.
    fn finish_generation(&mut self, cx: &mut Context<Self>) {
        self.show_chain_turn(ChainTurn::Idle, cx);
        self.generation = None;
        self.awaiting_reload = true;
        cx.emit(ChatViewEvent::Settled);
        cx.notify();
    }

    fn message_node(&self, index: usize) -> Option<NodeId> {
        self.messages()
            .get(index)
            .and_then(|message| message.node_id)
    }

    fn switch_branch(&mut self, index: usize, direction: Direction, cx: &mut Context<Self>) {
        if self.generation.is_some() {
            return;
        }
        if let Some(node_id) = self.message_node(index) {
            self.editing = None;
            self.held_edit = None;
            // A reply that could not be stored answers the branch on screen, not the next one.
            self.forget_draft();
            cx.emit(ChatViewEvent::SwitchBranch { node_id, direction });
        }
    }

    fn fork_message(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(node_id) = self.message_node(index) {
            cx.emit(ChatViewEvent::Fork { node_id });
        }
    }

    fn retry_message(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(node_id) = self.message_node(index) {
            self.begin(Request::RetryReply(node_id), window, cx);
        }
    }

    /// Switches message row `index` between the rendered message and its stored text.
    fn toggle_raw(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.messages().get(index) else {
            return;
        };
        let (Some(node_id), stored) = (message.node_id, message.stored_text.clone()) else {
            return;
        };
        if self.raw.remove(&node_id).is_none() {
            let state = cx.new(|cx| {
                let mut state = TextareaState::new(window, cx).auto_grow(1, RAW_MAX_ROWS);
                state.set_value(stored, window, cx);
                state
            });
            self.raw.insert(node_id, state);
        }
        cx.notify();
    }

    fn toggle_reasoning(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(node_id) = self.message_node(index) else {
            return;
        };
        let open = self.is_reasoning_open(index);
        self.reasoning_choices.insert(node_id, !open);
        cx.notify();
    }

    fn toggle_draft_reasoning(&mut self, cx: &mut Context<Self>) {
        self.draft_reasoning_choice = Some(!self.is_draft_reasoning_open());
        cx.notify();
    }

    /// Copies the text of row `index`, which for the streaming reply is what has arrived.
    fn copy_message(&mut self, index: usize, cx: &mut Context<Self>) {
        let streaming = self
            .draft_shown
            .as_ref()
            .filter(|_| index == self.messages().len())
            .map(|draft| &draft.text);
        let stored = self.messages().get(index).map(|message| &message.text);
        if let Some(text) = stored.or(streaming) {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            self.confirm_copy(index, Copied::Message, cx);
        }
    }

    fn hover_row(&mut self, index: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_row = Some(index);
        } else if self.hovered_row == Some(index) {
            self.hovered_row = None;
        } else {
            return;
        }
        cx.notify();
    }

    /// How many rows the list draws: the messages and the reply streaming in.
    fn row_count(&self) -> usize {
        self.messages().len() + usize::from(self.draft.is_some())
    }

    /// When a row that has the focus, or that an open menu would give it back to, is gone, the
    /// menu closes and the list takes the focus. Runs on every change of the view, before the
    /// rows are drawn and while the gone rows still hold their focus handles.
    fn keep_focus_on_drawn_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.row_count();
        let menu_returns_to = self.row_menu.read(cx).returns_focus_to().cloned();
        let focus_goes_with_a_row = self.message_focus.iter().skip(rows).any(|row| {
            row.contains_focused(window, cx)
                || menu_returns_to
                    .as_ref()
                    .is_some_and(|target| row.contains(target, window))
        });
        if focus_goes_with_a_row {
            self.row_menu.update(cx, |menu, cx| menu.close(cx));
            window.focus(&self.focus_handle, cx);
        }
    }

    fn open_editor(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.messages().get(index) else {
            return;
        };
        let Some(node_id) = message.node_id else {
            return;
        };
        if message.role == Role::User {
            // Edit is offered only with a connection, which counts the files the edit keeps.
            if let Some(connection) = self.connection.clone() {
                self.open_composer_edit(index, &connection, window, cx);
            }
            return;
        }
        let (role, original) = (message.role, message.stored_text.clone());
        self.show_editor(node_id, role, original.clone(), original, window, cx);
    }

    /// Opens the editor on message `node_id` holding `text`, with the caret after it. `original`
    /// is the stored text, which saving unchanged text is compared against. A user message is
    /// never edited here but in the composer (ADR-0032), so `role` is never [`Role::User`].
    fn show_editor(
        &mut self,
        node_id: NodeId,
        role: Role,
        original: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        debug_assert_ne!(role, Role::User, "user messages are edited in the composer");
        let state = cx.new(|cx| {
            // The row grows with its text and the transcript scrolls, so there is no row cap.
            TextareaState::new(window, cx)
                .auto_grow(1, usize::MAX)
                .submit_on_enter(true)
        });
        let last_line = u32::try_from(text.matches('\n').count()).unwrap_or(u32::MAX);
        state.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            // The column is clamped to the line's end, which puts the caret after the text.
            state.set_cursor_position(Position::new(last_line, u32::MAX), window, cx);
        });
        let subscription =
            cx.subscribe_in(&state, window, |view, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    view.commit_edit(window, cx);
                }
            });
        window.focus(&state.read(cx).focus_handle(cx), cx);
        self.editing = Some(Editing {
            node_id,
            role,
            original,
            state,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Closes the editor, which then takes back an edit held for it whose message is shown.
    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_none() {
            return;
        }
        let held = self.held_edit.take().filter(|held| {
            self.messages()
                .iter()
                .any(|message| message.node_id == Some(held.node_id))
        });
        match held {
            Some(held) => {
                self.show_editor(
                    held.node_id,
                    held.role,
                    held.original,
                    held.text,
                    window,
                    cx,
                );
            }
            None => {
                window.focus(&self.composer.read(cx).focus_handle(cx), cx);
                cx.notify();
            }
        }
    }

    /// Stores the edited text. Text that is blank stays in the editor, and text that did not
    /// change closes it without storing anything.
    fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_ref() else {
            return;
        };
        let text = editing.state.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        if text == editing.original {
            self.cancel_edit(window, cx);
            return;
        }
        if editing.role == Role::Summary && !self.can_condense() {
            self.show_note(SUMMARY_SAVE_WAITS, cx);
            return;
        }
        let request = Request::Edit {
            node_id: editing.node_id,
            role: editing.role,
            original: editing.original.clone(),
            text,
        };
        self.cancel_edit(window, cx);
        self.begin(request, window, cx);
    }

    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        self.drop_stale_paste_offer(cx);
        // Whether Send is enabled follows the text.
        self.list_commands_for_draft(cx);
        self.list_mentions_for_draft(cx);
        self.hide_who_speaks_next_for_typing(cx);
        self.recount_prompt(cx);
    }

    /// Opens the command drawer on the commands matching the composer's text, or on the Macros
    /// when it holds a Macro name being typed, or closes it when it holds neither.
    fn list_commands_for_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        self.suggestions = if macro_name_prefix(&text).is_some() {
            self.macro_suggestions(&text, cx)
        } else {
            self.macro_listing = MacroListing::Idle;
            let answerer = self.answerer();
            Suggestions::for_text(&text).and_then(|suggestions| {
                suggestions.keeping(|command| {
                    answerer == Answerer::Cast || !slash_commands::group_only(command)
                })
            })
        };
        self.drawer_scroll.scroll_to_item(0);
        cx.notify();
    }

    /// Closes the command and mention drawers and leaves the composer's text as it is.
    fn close_command_list(&mut self, cx: &mut Context<Self>) {
        if self.suggestions.take().is_some() | self.mentions.take().is_some() {
            cx.notify();
        }
    }

    /// Counts the prompt that sending what is composed would build, once changes have paused for
    /// [`COUNT_DEBOUNCE`]. The count shown stays until the new one is known.
    ///
    /// Each count reads the session and `config.toml` again, so it cannot drift from what sending
    /// reads. Its owner asks again after the Library stores what a prompt may name; edits to the
    /// file are picked up at the next change of the draft, the session or the connection. While
    /// the server cannot count, each count asks the owner to probe it again.
    pub(crate) fn recount_prompt(&mut self, cx: &mut Context<Self>) {
        cx.emit(ChatViewEvent::PromptChanged);
        if self.connection.is_none() || self.shown.is_none() {
            self.count_task = None;
            self.prompt_tokens = None;
            self.context_limit = None;
            return;
        }
        if self.tokenizer_state == TokenizerState::Failed {
            cx.emit(ChatViewEvent::TokenizerFailed);
        }
        self.count_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COUNT_DEBOUNCE).await;
            let Ok(Some(read)) = this.update(cx, |view, cx| view.read_next_prompt(cx)) else {
                return;
            };
            let prompt = match read.await {
                Ok(Ok(prompt)) => prompt,
                Ok(Err(error)) => {
                    tracing::warn!(error = %error_chain(&error), "chat_view.prompt_read");
                    this.update(cx, |view, cx| {
                        view.prompt_tokens = None;
                        view.context_limit = None;
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    tracing::error!(error = %error_chain(&error), "chat_view.prompt_read");
                    return;
                }
            };
            let context_limit = prompt.context_limit();
            // The sender is dropped with this task, which cancels a count a later change has
            // replaced, along with any request it is waiting for.
            let (_superseded_by_next_count, replaced) = oneshot::channel::<()>();
            let Ok(counting) = this.update(cx, |view, cx| {
                let (tokenizer, last_drop) = (view.tokenizer_state, view.last_drop);
                tokio_bridge::spawn(cx, async move {
                    tokio::select! {
                        _ = replaced => None,
                        counted = prompt.token_count(tokenizer, last_drop) => Some(counted),
                    }
                })
            }) else {
                return;
            };
            match counting.await {
                Ok(Some(counted)) => {
                    this.update(cx, |view, cx| {
                        view.tokenizer_state = counted.state;
                        view.last_drop = counted.dropped;
                        view.prompt_tokens = Some(counted.count);
                        view.context_limit = Some(context_limit);
                        cx.notify();
                    })
                    .ok();
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(error = %error_chain(&error), "chat_view.prompt_count")
                }
            }
        }));
    }

    /// Hands over the prompt reads begun so far, to be waited for. Disconnect first, so that no
    /// further read opens the database.
    pub(crate) fn take_prompt_reads(&mut self) -> PromptReads {
        std::mem::replace(&mut self.prompt_reads, PromptReads::new())
    }

    /// Reads, off the foreground, what the next prompt would be built from.
    fn read_next_prompt(
        &self,
        cx: &App,
    ) -> Option<impl Future<Output = Result<Result<NextPrompt, ChatError>, TokioBridgeError>> + use<>>
    {
        let connection = self.connection.clone()?;
        let session_id = self.shown.as_ref()?.id.clone();
        let draft = message_text(&self.composer.read(cx).value()).to_owned();
        let editing = self.composer_edit_node();
        let reading = self.prompt_reads.guard();
        Some(tokio_bridge::spawn_blocking(cx, move || {
            let _reading = reading;
            let context = connection.read_context()?;
            chat::next_prompt(&context, &session_id, &draft, editing)
        }))
    }

    /// Moves the selected suggestion; keeps the key for the composer when none are shown.
    fn move_suggestion(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.move_mention(delta, cx) {
            return;
        }
        if let Some(suggestions) = self.suggestions.as_mut() {
            suggestions.move_selection(delta);
            self.drawer_scroll
                .scroll_to_item(suggestions.selected_index());
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Takes the selected suggestion into the composer unless the text already names it. Returns
    /// what was done, or `None` when no suggestions are shown.
    fn accept_suggestion(
        &mut self,
        key: AcceptKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Acceptance> {
        let text = self.composer.read(cx).value().to_string();
        let acceptance = self.suggestions.as_ref()?.accept(&text, key);
        self.apply_acceptance(&acceptance, window, cx);
        Some(acceptance)
    }

    /// Chooses whether reasoning the user has not opened or closed is expanded.
    pub(crate) fn set_show_thinking(&mut self, show_thinking: bool, cx: &mut Context<Self>) {
        self.show_thinking = show_thinking;
        cx.notify();
    }

    /// Chooses how much of the pane the message column and the dock take.
    pub(crate) fn set_chat_width(&mut self, chat_width: ChatWidth, cx: &mut Context<Self>) {
        self.chat_width = chat_width;
        cx.notify();
    }

    /// Chooses whether Enter or Shift+Enter sends the composer's text.
    pub(crate) fn set_send_with_enter(&mut self, send_with_enter: bool, cx: &mut Context<Self>) {
        self.send_with_enter = send_with_enter;
        self.composer.update(cx, |composer, cx| {
            composer.set_submit_on_enter(send_with_enter, cx);
        });
    }

    /// The key that sends chooses the highlighted mention, completes a partial command name,
    /// and otherwise submits the composer.
    fn enter_in_composer(&mut self, enter: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        let sends = !enter.secondary && enter.shift != self.send_with_enter;
        if !sends {
            return;
        }
        if self.take_selected_mention(window, cx)
            || self.hold_submit_while_reading()
            || !matches!(
                self.accept_suggestion(AcceptKey::Submit, window, cx),
                None | Some(Acceptance::Run)
            )
        {
            cx.stop_propagation();
        } else if !self.send_with_enter {
            // Left to the text area, Shift+Enter would add a line before it was sent.
            self.submit_composer(window, cx);
            cx.stop_propagation();
        }
    }

    /// Does what the key that sends does once nothing holds it: takes the selected suggestion
    /// unless the text already names it, and otherwise submits the composer.
    fn submit_with_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.accept_suggestion(AcceptKey::Submit, window, cx),
            None | Some(Acceptance::Run)
        ) {
            self.submit_composer(window, cx);
        }
    }

    fn tab_in_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_selected_mention(window, cx)
            || self
                .accept_suggestion(AcceptKey::Fill, window, cx)
                .is_some()
        {
            cx.stop_propagation();
        }
    }

    fn close_suggestions(&mut self, cx: &mut Context<Self>) {
        if self.suggestions.take().is_some() | self.mentions.take().is_some() {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Re-reads where the list is after the user scrolled it.
    fn sync_follow(&mut self) {
        self.follow.scrolled_to(
            self.scroll.offset().y.as_f32(),
            self.scroll.max_offset().y.as_f32(),
        );
    }

    fn move_message(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .message_focus
            .iter()
            .position(|focus| focus.contains_focused(window, cx));
        let Some(index) = cursor_step(current, self.message_focus.len(), direction) else {
            cx.propagate();
            return;
        };
        window.focus(&self.message_focus[index], cx);
        self.follow.following = false;
        self.scroll.scroll_to_item(self.list_child_index(index));
        cx.notify();
    }

    /// Makes the rendered markdown of every row, and of the reply streaming in, follow the text
    /// now on screen. A row whose text did not change is not parsed again, and the renderer
    /// appends to a row whose text only grew.
    fn sync_markdown(&mut self, cx: &mut Context<Self>) {
        let Self {
            shown,
            bodies,
            draft,
            draft_speaker,
            draft_body,
            draft_shown,
            reasoning,
            display,
            ..
        } = self;
        let messages = shown.as_ref().map_or(&[][..], |shown| &shown.messages);
        bodies.truncate(messages.len());
        while bodies.len() < messages.len() {
            bodies.push(RowBody::new(cx));
        }
        for (body, message) in bodies.iter_mut().zip(messages) {
            body.show(&message.text, cx);
        }
        *draft_shown = draft.as_ref().map(|draft| {
            let speaker = draft_speaker.as_ref().map(|speaker| &speaker.id);
            let names = shown
                .as_ref()
                .and_then(|shown| shown.authors.role_names(Role::Assistant, speaker));
            display.shown_draft(names.as_ref(), reasoning, draft)
        });
        if let Some(draft) = draft_shown {
            let text = if draft.text.is_empty() {
                WAITING_FOR_REPLY
            } else {
                &draft.text
            };
            draft_body.show(text, cx);
        }
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.file_drag_over_composer = false;
        }
        if self.follow.following() {
            self.scroll.scroll_to_bottom();
        }
        self.sync_markdown(cx);
        // Each row, the streaming one included, has its own focus handle. A reply keeps the
        // handle it streamed under once it is stored.
        let row_count = self.row_count();
        self.message_focus
            .resize_with(row_count, || cx.focus_handle());
        self.portrait_focus
            .resize_with(row_count, || cx.focus_handle().tab_stop(true));
        self.sync_chip_focus(cx);
        let rows: Vec<_> = self
            .messages()
            .iter()
            .zip(&self.bodies)
            .enumerate()
            .map(|(index, (message, body))| {
                let row = self.stored_row(index, message, body, window, cx);
                message_row::in_column(row, self.chat_width)
            })
            .collect();
        let divider = self
            .shows_not_sent_divider()
            .then(|| message_row::in_column(Self::not_sent_divider(cx), self.chat_width));
        let list = v_flex()
            .id("chat-message-list")
            .role(gpui::Role::Log)
            .aria_label("Messages")
            .track_focus(&self.focus_handle)
            .key_context(MESSAGES_CONTEXT)
            .tab_stop(true)
            .map(|element| theme::focus_ring(element, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .rounded(cx.theme().radius)
            .map(message_row::lane_padding)
            .on_action(cx.listener(|view, _: &PreviousItem, window, cx| {
                view.move_message(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|view, _: &NextItem, window, cx| {
                view.move_message(CursorDirection::Next, window, cx);
            }))
            .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _: &ScrollEvent, window, cx| {
                // The list's own handler has or has not moved it yet, depending on dispatch
                // order, so look after the event is fully handled.
                cx.defer_in(window, |view, _, _| view.sync_follow());
            }))
            .children(divider)
            .children(rows)
            .when(self.draft.is_some(), |list| {
                let row = self.streaming_row(window, cx);
                list.child(message_row::in_column(row, self.chat_width))
            })
            .when_some(self.error.clone(), |list, message| {
                let line = self.failure_line(message, cx);
                list.child(message_row::in_column(line, self.chat_width))
            });

        let (rail_watcher, rail) = self.prompt_rail(cx);
        // The rail lies over the list rather than in it, so that it neither shifts the rows'
        // child indices nor scrolls with them.
        let list = v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(rail_watcher)
            .children(rail);

        let unavailable = self.unavailable.clone();
        let docked = self.docked_element(cx);

        // What is docked under the messages keeps its own padding, apart from the lane's.
        let dock = v_flex()
            .debug_selector(|| DOCK_SELECTOR.to_owned())
            .px(DOCK_PADDING_X)
            .pb(DOCK_PADDING_BOTTOM)
            .gap_2()
            .when_some(self.note.clone(), |dock, note| {
                dock.child(
                    div()
                        .debug_selector(|| COMMAND_NOTE_SELECTOR.to_owned())
                        .text_color(cx.theme().warning)
                        .child(note),
                )
            })
            .when_some(unavailable, |dock, reason| {
                dock.child(
                    div()
                        .debug_selector(|| UNAVAILABLE_SELECTOR.to_owned())
                        .text_color(cx.theme().danger)
                        .child(reason),
                )
            })
            .child(self.composer_area(docked, cx));
        // As wide as the list's content, so that the dock and the rows share one column.
        let dock = v_flex()
            .px(theme::FOCUS_RING_WIDTH)
            .child(message_row::centered_column(dock, self.chat_width));

        let chat_top = self.chat_top.clone();
        v_flex()
            .debug_selector(|| CHAT_SELECTOR.to_owned())
            .size_full()
            .child(self.row_menu.clone())
            .child(
                gpui::canvas(
                    move |bounds, _, _| chat_top.set(Some(bounds.top())),
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_action(cx.listener(|view, _: &Escape, window, cx| {
                if view.editing.is_some() {
                    view.cancel_edit(window, cx);
                } else if view.generation.is_some() {
                    view.stop_generation(cx);
                } else {
                    cx.propagate();
                }
            }))
            .child(list)
            .child(dock)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn stored(node_id: NodeId, role: Role, text: &str) -> ChatMessage {
        ChatMessage {
            node_id: Some(node_id),
            ..ChatMessage::pending(role, text, &DisplaySettings::new(&[], None), None)
        }
    }

    /// A chat window showing a stored session of `messages`.
    fn chat_showing(
        messages: Vec<ChatMessage>,
        cx: &mut TestAppContext,
    ) -> (Entity<ChatView>, &mut VisualTestContext) {
        cx.update(gpui_component::init);
        let display = Arc::new(DisplaySettings::new(&[], None));
        let (chat, visual) = cx.add_window_view(|window, cx| ChatView::new(display, window, cx));
        chat.update_in(visual, |chat, window, cx| {
            chat.show(
                Some(ShownSession {
                    id: "session".to_owned(),
                    name: "Session".to_owned(),
                    message_count: messages.len(),
                    messages,
                    authors: MessageAuthors::default(),
                    speaker_mode: None,
                    new_round_speaks: false,
                    role_problem: None,
                }),
                window,
                cx,
            );
        });
        (chat, visual)
    }

    #[gpui::test]
    fn an_edit_refused_while_another_message_is_in_the_editor_comes_back_once_it_closes(
        cx: &mut TestAppContext,
    ) {
        let (chat, visual) = chat_showing(
            vec![
                stored(0, Role::User, "Question"),
                stored(1, Role::Assistant, "Answer"),
                stored(2, Role::User, "Another"),
                stored(3, Role::Assistant, "Second answer"),
            ],
            cx,
        );
        let refused = Request::Edit {
            node_id: 3,
            role: Role::Assistant,
            original: "Second answer".to_owned(),
            text: "Second answer, edited".to_owned(),
        };
        let editor_text = |visual: &mut VisualTestContext| {
            chat.read_with(visual, |chat, cx| chat.editor_text(cx))
        };

        chat.update_in(visual, |chat, window, cx| {
            chat.open_editor(1, window, cx);
            chat.request_refused(&refused, "refused".to_owned(), window, cx);
        });

        assert_eq!(
            editor_text(visual).as_deref(),
            Some("Answer"),
            "the open editor keeps what it holds"
        );
        chat.update_in(visual, |chat, window, cx| chat.cancel_edit(window, cx));
        assert_eq!(
            editor_text(visual).as_deref(),
            Some("Second answer, edited")
        );
        chat.update_in(visual, |chat, window, cx| chat.cancel_edit(window, cx));
        assert_eq!(editor_text(visual), None);
    }

    #[gpui::test]
    fn only_the_active_entries_of_sessions_still_listed_are_kept(cx: &mut TestAppContext) {
        let (chat, visual) = chat_showing(Vec::new(), cx);
        chat.update_in(visual, |chat, _, cx| {
            chat.apply(
                ChatEvent::PromptSent {
                    activations: Vec::new(),
                },
                cx,
            );
            chat.active_entries.insert("deleted".to_owned(), Vec::new());
        });

        chat.update(visual, |chat, _| {
            chat.forget_active_entries_except(&["session", "never sent"]);
        });

        let kept: Vec<String> = chat.read_with(visual, |chat, _| {
            chat.active_entries.keys().cloned().collect()
        });
        assert_eq!(kept, ["session"]);
    }

    #[gpui::test]
    fn send_is_unavailable_with_a_draft_but_no_connection(cx: &mut TestAppContext) {
        let (chat, visual) = chat_showing(Vec::new(), cx);

        chat.update_in(visual, |chat, window, cx| {
            chat.composer
                .update(cx, |composer, cx| composer.set_value("hi", window, cx));
        });

        assert_eq!(
            chat.read_with(visual, |chat, cx| chat.send_unavailable_reason(cx))
                .as_deref(),
            Some("The app is not connected to a server.")
        );
    }

    #[test]
    fn only_what_would_be_sent_as_a_message_is_counted_as_a_draft() {
        for (composed, sent) in [
            ("hello", "hello"),
            ("  /not a command", "  /not a command"),
            ("//escaped", "/escaped"),
            ("/new", ""),
            ("/no-such-command and more", ""),
            ("", ""),
        ] {
            assert_eq!(message_text(composed), sent, "{composed:?}");
        }
    }

    #[test]
    fn a_new_list_follows() {
        assert!(AutoFollow::new().following());
    }

    #[test]
    fn scrolling_up_stops_following_and_returning_to_the_bottom_resumes_it() {
        let mut follow = AutoFollow::new();

        follow.scrolled_to(-150.0, 400.0);
        assert!(!follow.following());

        follow.scrolled_to(-399.0, 400.0);
        assert!(
            follow.following(),
            "within the tolerance of the end counts as the bottom"
        );

        follow.scrolled_to(-400.0, 400.0);
        assert!(follow.following());
    }

    #[test]
    fn a_list_that_fits_is_always_at_the_bottom() {
        let mut follow = AutoFollow::new();

        follow.scrolled_to(0.0, 0.0);

        assert!(follow.following());
    }

    #[test]
    fn failures_name_the_url_and_the_status_when_there_was_one() {
        assert_eq!(
            describe_failure("http://h/v1/completions", Some(500), "boom"),
            "Request to http://h/v1/completions failed with HTTP status 500: boom"
        );
        assert_eq!(
            describe_failure("http://h/v1/completions", Some(503), " "),
            "Request to http://h/v1/completions failed with HTTP status 503."
        );
        assert_eq!(
            describe_failure("http://h/v1/completions", None, "connection refused"),
            "Could not reach http://h/v1/completions: connection refused"
        );
    }
}
