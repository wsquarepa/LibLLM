//! The chat pane: the open session's messages, the reply as it streams in, and the composer with
//! the session's chips in its footer and the next prompt's token count under it.
//!
//! The view owns what it shows and talks to the application crate's chat operations itself. It
//! reports [`ChatViewEvent::Stored`] as a generation goes on, so the owner can list what is stored,
//! and [`ChatViewEvent::Settled`] when it has ended, so the owner can reload the stored session and
//! hand it back through [`ChatView::show`].

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use adamantine_app::attachments::Attachment;
use adamantine_app::branches;
use adamantine_app::chat::turn::{Ask, Storing, Turn, read_prompt, run_turn};
use adamantine_app::chat::{
    ChatConnection, ChatContext, ChatError, ConnectionGuard, Direction, NextPrompt, SessionLane,
    StopHandle, TokenizerState, TurnOverrides, UnsavedReply,
};
use adamantine_app::conversation_export::ExportFormat;
use adamantine_app::display::{DisplaySettings, ShownMessage};
use adamantine_app::message_header::{MessageAuthors, sent_label};
use adamantine_app::prompt::{Activation, RoleNames};
use adamantine_app::server_template::TemplateSuggestion;
use adamantine_app::sessions::NextSpeaker;
use adamantine_core::character::CharacterId;
use adamantine_core::commands::{self, Input};
use adamantine_core::config::{ChatWidth, FilesConfig};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::{NodeId, Role, Session, now_iso8601};
use adamantine_core::text::error_chain;
use gpui::{
    App, AppContext as _, AvailableSpace, Bounds, ClipboardItem, ContentMask, Context, Entity,
    EventEmitter, FocusHandle, Focusable, Hsla, Image, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Render, ScrollEvent, ScrollHandle, SharedString, Size,
    StatefulInteractiveElement as _, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Enter, Escape, InputContent, InputEvent, TextareaState};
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
use self::composer_edit::ComposerEdit;
use self::composer_rooms::ComposerRooms;
use self::condensing::{ActiveCondensing, CondenseFailure};
use self::drawer::{Beneath, MacroList};
pub use self::drawer::{Drawer, NEW_MACRO_LABEL, Unlisted};
pub use self::drawer_view::{
    DRAWER_HEADING_SELECTOR, DRAWER_SELECTOR, DRAWER_UNLISTED_SELECTOR, drawer_name_selector,
    drawer_row_selector,
};
use self::enter::{Blocked, Note};
pub(crate) use self::file_rows::token_count;
pub use self::file_rows::{AttachedFile, attachment_chip_selector, attachment_chip_size_selector};
use self::held_row::{Place, Reveal};
pub(crate) use self::in_flight::InFlight;
use self::message_list::{MessageList, Painted, RowKey};
use self::pending_attachments::PendingAttachments;
pub(crate) use self::pending_write::{PendingWrite, WriteDone};
pub use self::portrait_viewer::{PORTRAIT_VIEWER_FAILURE_SELECTOR, PORTRAIT_VIEWER_SELECTOR};
use self::prompt_rail::RailLayout;
pub use self::prompt_rail::{
    ACTIVE_TICK_SELECTOR, PROMPT_GROUP_SELECTOR, PROMPT_PREVIEW_SELECTOR, PROMPT_RAIL_SELECTOR,
    prompt_tick_selector,
};
use self::row_edit::Editing;
pub use self::row_edit::{EDIT_SAVE_WAITS, RowEdit};
pub use self::steering::{
    NEXT_ROUND_SELECTOR, SpeakerChoices, WHO_SPEAKS_NEXT_STATUS_SELECTOR, speaker_choice_selector,
};
pub use self::summary_row::{
    NOT_SENT_DIVIDER_SELECTOR, summary_failure_selector, summary_regenerate_selector,
    summary_toggle_selector,
};
pub use self::template_banner::TemplateBannerAction;
pub(crate) use self::turn::MESSAGE_NOT_SENT;
use self::unsaved::Progress;
pub use self::unsaved::{EDIT_IS_OPEN, Save};
pub(crate) use self::unsaved::{Refused, Unkept};
use self::unsent::Unsent;
use crate::composer_chips::ComposerChips;
use crate::copy_feedback::Confirmation;
use crate::keyboard::{CursorDirection, MESSAGES_CONTEXT, NextItem, PreviousItem, cursor_step};
use crate::markdown::{markdown_state, prepare};
use crate::panes::CHAT_SELECTOR;
use crate::portrait::PortraitId;
use crate::row_menu::RowMenu;
use crate::sidebar::message_hits::UnopenedHit;
use crate::theme;
use crate::theme::app_colours::speaker_colour;
use crate::tokio_bridge::{self, TokioBridgeError};

mod attach;
mod attachment_viewer;
mod code_blocks;
mod composer;
mod composer_edit;
mod composer_rooms;
mod condensing;
mod dock;
mod drawer;
mod drawer_view;
mod enter;
mod external_files;
mod file_rows;
mod held_row;
mod in_flight;
mod mention_chip;
mod message_actions;
mod message_list;
mod message_row;
mod pending_attachments;
mod pending_write;
mod portrait_viewer;
mod prompt_rail;
mod row_edit;
mod steering;
mod summary_row;
mod template_banner;
mod turn;
mod turn_prompt_preview;
mod unsaved;
mod unsent;
mod viewer_summary;

pub const MESSAGE_LIST_SELECTOR: &str = "chat-messages";
/// Names each row's wrapper in the message column, which all have the column's bounds.
pub const MESSAGE_COLUMN_SELECTOR: &str = "chat-message-column";
/// Names the dock under the messages, which has the message column's bounds.
pub const DOCK_SELECTOR: &str = "chat-dock";
pub const DRAFT_SELECTOR: &str = "chat-draft";
/// The start screen headline.
pub const NO_SESSION_SELECTOR: &str = "chat-no-session";
pub const START_CHARACTER_SELECTOR: &str = "start-choose-character";
/// Names the empty composer's text.
pub const PLACEHOLDER_SELECTOR: &str = "composer-placeholder";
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
/// Names the failure line's button that opens Settings.
pub const FAILURE_SETTINGS_SELECTOR: &str = "chat-failure-settings";
/// Names the line that says the last message has no reply.
pub const UNANSWERED_SELECTOR: &str = "chat-unanswered";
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
/// Names the area of the composer card that holds the thumbnails and, in a session, the
/// refusals.
pub const ATTACHMENTS_SELECTOR: &str = "chat-attachments";
/// Names the prompt over the composer card while files are dragged over it.
pub const DROP_TO_ATTACH_SELECTOR: &str = "chat-drop-to-attach";
/// Names the paste row's button that pastes the path as text.
pub const PASTE_AS_TEXT_SELECTOR: &str = "chat-paste-as-text";
/// Names the paste row's button that attaches the pasted path's file.
pub const PASTE_ATTACH_SELECTOR: &str = "chat-paste-attach";
/// Names each line that says why a file was refused.
pub const ATTACH_REFUSAL_SELECTOR: &str = "chat-attach-refusal";
/// Names the line over the composer card while a reply generates.
pub const WRITING_STATUS_SELECTOR: &str = "chat-writing-status";
/// Names the part of that line after the writer's name.
pub const WRITING_ACTIVITY_SELECTOR: &str = "chat-writing-activity";
/// Names the live region of that line that announces who is replying in a group.
pub const REPLYING_STATUS_SELECTOR: &str = "chat-replying-status";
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
/// The note a slash command leaves, floating over the composer.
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

/// Names the time in the header of message row `index` while the action pill leaves it to be
/// seen.
pub fn uncovered_time_selector(index: usize) -> String {
    format!("chat-message-{index}-uncovered-time")
}

/// Names the display rules icon of message row `index` while the action pill leaves it to be
/// seen.
pub fn uncovered_badge_selector(index: usize) -> String {
    format!("chat-message-{index}-uncovered-badge")
}

/// Names the shortened name that stands in for an author's while the action pill of row `index`
/// reaches it.
pub fn covered_name_selector(index: usize) -> String {
    format!("chat-message-{index}-covered-name")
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

/// Changes pause this long before the next prompt is counted, so a burst of keystrokes costs one
/// count.
pub(crate) const COUNT_DEBOUNCE: Duration = Duration::from_millis(300);
/// How often the line over the composer counts another second of a reply.
const STATUS_TICK: Duration = Duration::from_secs(1);
/// How many lines of why nothing can be sent are in view. The half says that there is more.
const UNAVAILABLE_LINES: f32 = 3.5;
const NO_SESSION: &str = "What should we chat about today?";
/// What is docked under the messages is this far in from the pane's sides and its bottom.
const DOCK_PADDING_X: Pixels = px(16.);
const DOCK_PADDING_BOTTOM: Pixels = px(12.);
/// The fewest and the most lines the docked composer grows between.
const DOCKED_ROWS: (usize, usize) = (1, 8);
const RAW_MAX_ROWS: usize = 30;
/// Shown in place of a reply that has not produced any text yet.
const WAITING_FOR_REPLY: &str = "...";
/// Keeps the line of a reply's text once its thinking shows that it is under way.
const LINE_FOR_THE_TEXT: &str = "\u{a0}";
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
    /// The stored pictures of the `authors`. One without a picture draws a monogram.
    pub portraits: HashMap<PortraitId, Arc<Image>>,
    /// How a group picks its next speaker; `None` for a session that is not a group.
    pub(crate) speaker_mode: Option<ChatMode>,
    /// Who speaks first in a new round of the group's turn chain.
    pub(crate) next_speaker: NextSpeaker,
    pub(crate) character_deleted: bool,
    pub(crate) role_problem: Option<SharedString>,
}

/// What a jump to a message of the shown session may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JumpInShown {
    /// Move the stored path to the message.
    Store,
    /// Nothing: the path may not move, and the message, on the Branch shown, was revealed.
    Revealed,
    /// Nothing: the path may not move and the message is off the Branch shown.
    Refused(UnopenedHit),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatViewEvent {
    /// A message was submitted with no session open. The owner creates one and submits the
    /// composer again once it is shown.
    StartSession,
    /// The turn that runs stored a message or a reply. The owner lists the sessions again, and the
    /// chat keeps showing the messages of the turn.
    Stored,
    /// A generation ended: the reply, the partial reply or only the user message is stored.
    Settled,
    /// The user saved an edit made in its row, or a reply that could not be stored. The owner
    /// stores it, tells the chat what came of it, and shows the session again.
    Save(Save),
    /// `/clear` returns to the start screen.
    OpenStartScreen,
    /// Open the wizard from the start screen.
    ChooseCharacter,
    /// The composer submitted a Macro invocation for the owner to expand.
    RunMacro(String),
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
    /// The user asked to export the conversation from the root up to this message.
    Export {
        node_id: NodeId,
        format: ExportFormat,
    },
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
    /// The Open Settings button of the failure line was pressed. The owner opens Settings on the
    /// Connection page, where what failed is set right.
    OpenConnectionSettings,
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

/// Who answers in the open session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answerer {
    /// One reply, by the session's character or by no one.
    Solo,
    /// A group's turn chain (ADR-0019), one member after another.
    Cast,
}

/// Whether a list that was scrolled to `offset_y` shows its end. GPUI's offset runs from zero down
/// to minus the largest offset.
fn at_bottom(offset_y: f32, max_offset_y: f32) -> bool {
    -offset_y >= max_offset_y - BOTTOM_TOLERANCE_PX
}

/// The reply streaming in, or the one that has arrived, for as long as it is shown as it streamed.
#[derive(Default)]
struct Draft {
    /// The member it is by, in a group.
    speaker: Option<CharacterId>,
    text: String,
    /// The model's thinking, ahead of the text.
    reasoning: String,
    thought: Thought,
    /// Whether the user opened its reasoning or closed it. Otherwise it follows `show_thinking`.
    reasoning_open: Option<bool>,
    /// It as it is shown, updated as the view renders.
    shown: Option<ShownMessage>,
}

impl Draft {
    /// It as the chat of `session` shows it.
    fn show(&self, session: Option<&ShownSession>, display: &DisplaySettings) -> ShownMessage {
        let names = session.and_then(|session| {
            session
                .authors
                .role_names(Role::Assistant, self.speaker.as_ref())
        });
        display.shown_draft(names.as_ref(), &self.reasoning, &self.text)
    }
}

#[derive(Default)]
enum Thought {
    #[default]
    Thinking,
    /// After this many seconds, when that is known.
    Finished(Option<u32>),
}

impl Thought {
    fn label(&self) -> String {
        match self {
            Self::Thinking => "Thinking".to_owned(),
            Self::Finished(seconds) => thought_label(*seconds),
        }
    }
}

pub(crate) fn thought_label(seconds: Option<u32>) -> String {
    match seconds {
        Some(seconds) => format!("Thought for {}", duration_label(u64::from(seconds))),
        None => "Thought".to_owned(),
    }
}

/// How long something has taken, as "59s", and from a minute on as "2m 5s", with no unit above
/// the minute.
fn duration_label(seconds: u64) -> String {
    match seconds / 60 {
        0 => format!("{seconds}s"),
        minutes => format!("{minutes}m {}s", seconds % 60),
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

/// Why the last request gave no whole reply, or what the user did failed, as shown over the
/// composer.
struct Failure {
    reason: SharedString,
    /// What its Details shows.
    report: SharedString,
    /// What answers again the message left without a whole reply.
    retry: Option<Ask>,
    /// Whether what sets it right is on the Connection page of Settings.
    set_right_in_connection_settings: bool,
}

impl Failure {
    /// A failure that `reason` says everything about.
    fn plain(reason: impl Into<SharedString>, retry: Option<Ask>) -> Self {
        let reason = reason.into();
        Self {
            report: reason.clone(),
            reason,
            retry,
            set_right_in_connection_settings: false,
        }
    }
}

/// What the user asked the model for.
#[derive(Clone)]
struct Request {
    ask: Ask,
    /// Where the name of the speaker an [`Ask::Send`] names is in its text, which was typed as a
    /// mention chip.
    mention: Option<Range<usize>>,
}

/// What to ask the model for once nothing is under way and all that is stored is on screen.
enum Asked {
    Request(Request),
    /// The last reply again. Which one that is shows only then, as a reply that is stopped for this
    /// leaves what had arrived of it as the last one.
    LastReply,
}

impl From<Ask> for Asked {
    fn from(ask: Ask) -> Self {
        Self::Request(Request { ask, mention: None })
    }
}

/// Where the open session is in asking the model and storing what it says.
#[derive(Default)]
enum TurnState {
    /// Nothing runs, and all that is shown is stored.
    #[default]
    Idle,
    Running(Box<Running>),
    /// A turn has ended, and the owner has not yet shown the session as stored since. Until it
    /// does, the reply stays on screen as it streamed, so the row that has the focus keeps it, and
    /// nothing new is started from what is on screen.
    Reloading {
        draft: Option<Draft>,
        next: Option<Asked>,
    },
    /// The reply arrived but could not be stored. It stays on screen, so the user keeps what they
    /// read, until a Save has stored it, or the next request or session takes its place.
    Unsaved {
        draft: Draft,
        reply: Box<UnsavedReply>,
        progress: Progress,
        /// What the user asked for before the reply was lost, until the owner has shown the session.
        next: Option<Asked>,
    },
}

impl TurnState {
    fn draft(&self) -> Option<&Draft> {
        match self {
            Self::Idle => None,
            Self::Running(running) => running.draft.as_ref(),
            Self::Reloading { draft, .. } => draft.as_ref(),
            Self::Unsaved { draft, .. } => Some(draft),
        }
    }

    fn draft_mut(&mut self) -> Option<&mut Draft> {
        match self {
            Self::Idle => None,
            Self::Running(running) => running.draft.as_mut(),
            Self::Reloading { draft, .. } => draft.as_mut(),
            Self::Unsaved { draft, .. } => Some(draft),
        }
    }

    fn running(&self) -> Option<&Running> {
        match self {
            Self::Running(running) => Some(running),
            _ => None,
        }
    }

    fn running_mut(&mut self) -> Option<&mut Running> {
        match self {
            Self::Running(running) => Some(running),
            _ => None,
        }
    }

    /// The reply that what arrives now belongs to, begun if none is.
    fn streaming_draft(&mut self) -> Option<&mut Draft> {
        Some(self.running_mut()?.draft.get_or_insert_default())
    }

    /// The reply on screen, while it is not stored.
    fn unsaved_reply(&self) -> Option<&UnsavedReply> {
        match self {
            Self::Unsaved {
                reply, progress, ..
            } if *progress != Progress::Stored => Some(reply),
            _ => None,
        }
    }

    fn is_saving_reply(&self) -> bool {
        matches!(self, Self::Unsaved { progress, .. } if *progress != Progress::NotSaving)
    }
}

/// A turn the view is following. Dropping it ends the turn, even one whose request is still being
/// stored.
struct Running {
    stop: StopHandle,
    request: Request,
    /// The messages shown before the request changed them, shown again if it is refused.
    before: Vec<ChatMessage>,
    /// What the line over the composer counts from: when the request was made, and in a group when
    /// the current speaker started or the choosing of the next one did.
    started_at: Instant,
    /// Whether what it posts is stored, after which it is no longer refused.
    posted: bool,
    /// How many replies it has stored so far.
    replies: usize,
    /// The reply streaming in: none between two replies of a group.
    draft: Option<Draft>,
    /// What the user asked for meanwhile, which starts once this has ended and the owner has shown
    /// what it stored.
    next: Option<Asked>,
    /// Held until the view has followed the request to its end.
    _in_flight: ConnectionGuard,
    events: Task<()>,
    /// Whether another session was opened since, so that its events are no longer shown.
    left: Rc<Cell<bool>>,
    /// Redraws that line as the seconds pass.
    _tick: Task<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.stop();
    }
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
            state: cx.new(|cx| markdown_state("", cx)),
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

/// What the row at one place in the list keeps for as long as a row is there, whichever message it
/// shows. It moves with its message when a Summary is put in above. A reply keeps the row it
/// streamed in once it is stored: its focus, and its text as drawn, which a new row would leave
/// blank until it was parsed.
struct Row {
    /// The message it shows.
    key: RowKey,
    focus: FocusHandle,
    /// The portrait tile, which a pictured author's tile is a tab stop by.
    portrait: FocusHandle,
    /// The chip of each file.
    files: Vec<FocusHandle>,
    /// Its text as rendered, once it has been drawn.
    body: Option<RowBody>,
    /// Where it was last painted.
    painted: Painted,
    /// Whether it held a part of the selected text when that was last looked for.
    holds_selection: bool,
    /// What the action pill would lie over in its header.
    covered: message_row::Covered,
}

impl Row {
    fn new(key: RowKey, cx: &mut App) -> Self {
        Self {
            key,
            focus: cx.focus_handle(),
            portrait: cx.focus_handle().tab_stop(true),
            files: Vec::new(),
            body: None,
            painted: Painted::default(),
            holds_selection: false,
            covered: message_row::Covered::default(),
        }
    }

    /// Has its rendered text show `text`.
    fn show(&mut self, text: &str, cx: &mut App) {
        self.body
            .get_or_insert_with(|| RowBody::new(cx))
            .show(text, cx);
    }
}

/// The session open in the chat and all that belongs to it. Showing another session replaces the
/// whole of it, so that nothing of the former one stays. With no session open it still holds what
/// the chat reports.
#[derive(Default)]
struct Open {
    session: Option<ShownSession>,
    turn: TurnState,
    /// What the session's turns and condensing it take turns in.
    lane: SessionLane,
    /// Condensing the session on its own, while it runs.
    condensing: Option<ActiveCondensing>,
    /// Whether a Summary is being asked for, by that condensing or by the turn: the line over the
    /// composer then says so to a request that waits for it, and Stop cancels it instead.
    summarizing: bool,
    /// Why the last condensing failed, which the docked banner reports until a later one
    /// succeeds.
    condense_failure: Option<CondenseFailure>,
    failure: Option<Failure>,
    /// What a slash command, or an action that cannot be done yet, wants to tell the user, shown
    /// floating over the composer until they type or send.
    note: Option<Note>,
    /// Why Enter last did nothing, while the hint under the composer reads it and so says it in
    /// place of a note, until they type.
    refused: Option<SharedString>,
    /// Whether the "Who speaks next?" banner is shown.
    asking_who_speaks: bool,
    /// The height of that banner with all of its names, as last drawn, which the list keeps free at
    /// its end. It outlasts the banner until the next request, so that hiding the banner moves no
    /// message.
    who_speaks_room: Pixels,
    /// The role problem whose banner the user closed.
    dismissed_role_problem: Option<SharedString>,
    editing: Option<Editing>,
    /// The row with the focus, or the one that had it when a dialog took it.
    focused_row: Option<FocusHandle>,
    /// The rows of the list, the reply streaming in last, kept in step with the messages as the
    /// view renders.
    rows: Vec<Row>,
    /// The rows of the user's own messages, in order, kept in step with `rows`.
    prompts: Vec<usize>,
    /// [`ChatView::unsent_count`], kept in step with `rows`.
    unsent: usize,
    /// How the messages whose look the user changed are shown.
    looks: HashMap<NodeId, MessageLook>,
    /// The row the pointer is over.
    hovered_row: Option<usize>,
    /// The message whose tick on the prompt rail the pointer is on.
    hovered_prompt: Option<usize>,
    /// The Copy button that confirms the last copy, while it does.
    copy_feedback: Option<Confirmation<CopyFeedback>>,
    place: Place,
    /// The row to scroll into view.
    reveal: Option<Reveal>,
    /// Whether the list was moved to where only its layout tells if that is its end.
    end_may_have_moved: bool,
    /// How many messages the last count left out, where the next one starts looking.
    last_drop: usize,
    prompt_tokens: Option<usize>,
    /// The most tokens the counted prompt may take, under the config it was counted with.
    context_limit: Option<usize>,
    /// The count under way. Replacing it drops what it would still have shown.
    count_task: Option<Task<()>>,
}

/// How one message is shown, apart from what is stored of it.
#[derive(Default)]
struct MessageLook {
    /// Its stored text, shown instead of the rendered message in a read-only field so it can be
    /// selected.
    raw: Option<Entity<TextareaState>>,
    /// Whether the user opened its reasoning or closed it. Otherwise it follows `show_thinking`.
    reasoning_open: Option<bool>,
    /// Whether the whole text of a Summary is shown rather than its first lines.
    expanded: bool,
    /// Whether the first lines of a Summary, as last laid out, leave some of its text out.
    cut: bool,
    /// Why the last regeneration of a Summary failed, until it is regenerated or edited.
    summary_failure: Option<CondenseFailure>,
}

pub struct ChatView {
    display: Arc<DisplaySettings>,
    /// The open session.
    open: Open,
    /// The status line's text as it was last drawn.
    drawn_status: Option<String>,
    /// Whether reasoning starts expanded.
    show_thinking: bool,
    row_menu: Entity<RowMenu>,
    /// Where replies are requested from. Each turn and each count reads `config.toml` again
    /// through it.
    connection: Option<ChatConnection>,
    /// Why nothing can be sent, while the settings the chat needs are not loaded.
    unavailable: Option<SharedString>,
    /// What the Server template banner offers, shown on whichever session is open.
    template_suggestion: Option<TemplateSuggestion>,
    /// What the drawer over the composer lists, while it is open.
    drawer: Option<Drawer>,
    /// The stored Macros, as the owner last gave them.
    macros: MacroList,
    /// Scrolls the drawer's rows to keep the highlighted one in view.
    drawer_scroll: ScrollHandle,
    /// Where the message list was painted, from the chat pane's top edge down, which bounds the
    /// height of what floats over it.
    list_bounds: Option<Bounds<Pixels>>,
    /// Where the composer card's top edge was painted, which the drawer rests on.
    card_top: Rc<Cell<Option<Pixels>>>,
    /// The user message the composer holds for editing, and the draft it set aside.
    composer_edit: Option<ComposerEdit>,
    composer: Entity<TextareaState>,
    /// The fewest and the most lines the composer's field shows.
    composer_rows: (usize, usize),
    /// Whether Enter sends what is composed. Otherwise Shift+Enter does, and Enter adds a line.
    send_with_enter: bool,
    /// How much of the pane the message column and the dock take.
    chat_width: ChatWidth,
    /// The messages typed and not sent in sessions that are not shown, by session id. `None` is the
    /// one typed with no session open.
    unsent: BTreeMap<Option<String>, Unsent>,
    /// The session created from the start screen since that was last shown, which the message typed
    /// there goes along into.
    start_draft_for: Option<String>,
    /// Held by the composer's round button, whether it reads Send or Stop.
    action_focus: FocusHandle,
    chips: Entity<ComposerChips>,
    /// The Active entries of the last prompt sent in each session since the app started, by
    /// session id. They are not stored.
    active_entries: HashMap<String, Vec<Activation>>,
    focus_handle: FocusHandle,
    /// The open attachment viewer, which is gone once its dialog is.
    viewer: Option<WeakEntity<AttachmentViewer>>,
    list: MessageList,
    /// The size of the window the last frame was drawn in.
    drawn_in: Option<Size<Pixels>>,
    /// Whether the connection's tokenizer has failed to count since it was reported.
    tokenizer_state: TokenizerState,
    /// The last write the window queued, such as of the open session's sampling preset or persona,
    /// which a request waits for so that it reads what the user picked.
    last_write: Option<PendingWrite>,
    /// The writes under way that move a stored Branch path, during which no reply is asked for: it
    /// would follow the Branch the write leads to, with the one it leaves on screen.
    path_writes: usize,
    /// Whether such a write has landed and the owner has yet to show where it led.
    branch_moved: bool,
    /// Whether the owner may be about to open a session, which a message then waits for rather
    /// than start another.
    opening: bool,
    /// Until the first listing succeeds or fails, neither composer position is known.
    listing_received: bool,
    /// The turns, and the database reads of counts, which go on after their task is dropped.
    in_flight: InFlight,
    /// Whether files dragged from the platform are over the composer, where a drop attaches
    /// rather than imports.
    file_drag_over_composer: bool,
    /// A pasted path to a file, offered for attaching in its text's place.
    paste_offer: Option<external_files::PasteOffer>,
    /// How many lookups of pasted paths hold a thread now, shared with each lookup's thread,
    /// which gives its place back when the filesystem answers.
    running_lookups: Arc<AtomicUsize>,
    /// Paste as text, which takes the focus when the row is shown.
    paste_focus: FocusHandle,
    /// The paste row, which tells whether anything in it has the focus.
    paste_row_focus: FocusHandle,
    /// The files attached to the draft, which a send stores ahead of its text.
    attachments: PendingAttachments,
    rooms: ComposerRooms,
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
        let composer =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(DOCKED_ROWS.0, DOCKED_ROWS.1));
        let subscription = cx.subscribe_in(
            &composer,
            window,
            |view, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => view.draft_changed(cx),
                InputEvent::Focus => view.relist_drawer(cx),
                // Switching to another window reports a blur too, and the drawer is still wanted
                // on the way back.
                InputEvent::Blur if window.is_window_active() => view.close_drawer(cx),
                // The key that sends never reaches the text area: `enter_in_composer` takes it.
                InputEvent::PressEnter { .. } | InputEvent::Blur => {}
            },
        );
        let changed = cx.observe_in(&cx.entity(), window, |view, _, window, cx| {
            view.keep_focus_on_drawn_rows(window, cx);
            view.keep_focus_off_disabled_send(window, cx);
            view.drop_stale_note(cx);
        });
        let composer_focus = composer.focus_handle(cx);
        let chips = cx.new(|cx| ComposerChips::new(composer_focus, cx));
        let chips_changed = cx.observe(&chips, |view, _, cx| {
            if view.character_deleted(cx) {
                cx.notify();
            }
        });
        Self {
            display,
            open: Open::default(),
            drawn_status: None,
            show_thinking: false,
            row_menu: cx.new(|_| RowMenu::default()),
            connection: None,
            unavailable: None,
            template_suggestion: None,
            drawer: None,
            macros: Err(Unlisted::Reading),
            drawer_scroll: ScrollHandle::new(),
            list_bounds: None,
            card_top: Rc::default(),
            composer_edit: None,
            unsent: BTreeMap::new(),
            start_draft_for: None,
            composer,
            composer_rows: DOCKED_ROWS,
            send_with_enter: true,
            chat_width: ChatWidth::default(),
            action_focus: cx.focus_handle(),
            chips,
            active_entries: HashMap::new(),
            focus_handle: cx.focus_handle(),
            viewer: None,
            list: MessageList::new(cx),
            drawn_in: None,
            tokenizer_state: TokenizerState::default(),
            last_write: None,
            path_writes: 0,
            branch_moved: false,
            opening: false,
            listing_received: false,
            in_flight: InFlight::default(),
            file_drag_over_composer: false,
            paste_offer: None,
            running_lookups: Arc::default(),
            paste_focus: cx.focus_handle().tab_stop(true),
            paste_row_focus: cx.focus_handle(),
            attachments: PendingAttachments::default(),
            rooms: ComposerRooms::default(),
            files: FilesConfig::default(),
            _subscriptions: vec![subscription, changed, chips_changed],
        }
    }

    /// Makes every request from now on wait for `write` before it reads the session, the config and
    /// what else a prompt is built from.
    pub(crate) fn wait_for_write(&mut self, write: PendingWrite) {
        self.last_write = Some(write);
    }

    /// Holds what asks for a reply until the matching [`path_write_ended`](Self::path_write_ended),
    /// for a write that moves a stored Branch path.
    pub(crate) fn path_write_started(&mut self, cx: &mut Context<Self>) {
        self.path_writes += 1;
        cx.notify();
    }

    /// Ends the hold [`path_write_started`](Self::path_write_started) took, once its write has
    /// landed or failed.
    pub(crate) fn path_write_ended(&mut self, cx: &mut Context<Self>) {
        debug_assert!(
            self.path_writes > 0,
            "a path write ended that never started"
        );
        self.path_writes = self.path_writes.saturating_sub(1);
        cx.notify();
    }

    /// Goes on holding it until the owner, which is reading the session again, has shown the Branch
    /// the write led to or said that it cannot.
    pub(crate) fn wait_for_branch(&mut self, cx: &mut Context<Self>) {
        self.branch_moved = true;
        cx.notify();
    }

    /// Whether the Branch on screen may not be the one that is stored.
    fn is_moving_branch(&self) -> bool {
        self.path_writes > 0 || self.branch_moved
    }

    pub(crate) fn set_opening(&mut self, opening: bool, cx: &mut Context<Self>) {
        if self.opening != opening {
            self.opening = opening;
            cx.notify();
        }
    }

    /// The chips of the composer footer.
    pub fn chips(&self) -> &Entity<ComposerChips> {
        &self.chips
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
        self.open.session.as_ref()
    }

    /// The messages on screen, in order, not counting the reply still streaming.
    pub fn messages(&self) -> &[ChatMessage] {
        self.shown().map_or(&[], |shown| &shown.messages)
    }

    /// The reply as received so far, while one is streaming, or as it arrived when it could not
    /// be stored.
    pub fn draft(&self) -> Option<&str> {
        self.open.turn.draft().map(|draft| draft.text.as_str())
    }

    /// Whether the reply on screen arrived but could not be stored.
    pub fn is_draft_unsaved(&self) -> bool {
        self.open.turn.unsaved_reply().is_some()
    }

    /// Asks the owner to store the reply that arrived but could not be stored, as it arrived. Once
    /// it is stored the owner shows it with the session; a reply that still cannot be stored stays
    /// on screen and says why. Save is disabled while condensing runs.
    pub fn save_unsaved_reply(&mut self, cx: &mut Context<Self>) {
        if !self.can_condense() {
            return;
        }
        if let TurnState::Unsaved {
            reply, progress, ..
        } = &mut self.open.turn
        {
            *progress = Progress::Saving;
            cx.emit(ChatViewEvent::Save(Save::Reply(reply.clone())));
            cx.notify();
        }
    }

    /// The model's thinking received so far in the current reply, shown collapsed above it.
    pub fn reasoning(&self) -> &str {
        self.open.turn.draft().map_or("", |draft| &draft.reasoning)
    }

    pub fn is_generating(&self) -> bool {
        self.open.turn.running().is_some()
    }

    /// Why the last send failed, as shown over the composer.
    pub fn error(&self) -> Option<&str> {
        self.open
            .failure
            .as_ref()
            .map(|failure| failure.reason.as_ref())
    }

    /// Why sending is unavailable, shown over the composer until the settings load.
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }

    /// Whether the error shown offers a retry of the reply.
    pub fn can_retry(&self) -> bool {
        self.open
            .failure
            .as_ref()
            .is_some_and(|failure| failure.retry.is_some())
    }

    /// What the editor holds, while a message is open in it.
    pub fn editor_text(&self, cx: &gpui::App) -> Option<String> {
        self.open
            .editing
            .as_ref()
            .map(|editing| editing.state.read(cx).value().to_string())
    }

    /// Whether a message is open in the editor.
    pub fn is_editing(&self) -> bool {
        self.open.editing.is_some()
    }

    /// The tokens of the prompt that sending what is composed would build, once counted.
    pub fn prompt_tokens(&self) -> Option<usize> {
        self.open.prompt_tokens
    }

    /// What the last slash command told the user, as shown floating over the composer.
    pub fn note(&self) -> Option<&str> {
        self.open.note.as_ref().map(|note| note.text.as_ref())
    }

    /// Whether message row `index` itself has the keyboard focus.
    pub fn message_focused(&self, index: usize, window: &Window) -> bool {
        self.open
            .rows
            .get(index)
            .is_some_and(|row| row.focus.is_focused(window))
    }

    /// Whether the portrait of row `index` has the keyboard focus.
    pub fn portrait_focused(&self, index: usize, window: &Window) -> bool {
        self.open
            .rows
            .get(index)
            .is_some_and(|row| row.portrait.is_focused(window))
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
        if index >= self.messages().len() || self.raw_state(index).is_some() {
            return None;
        }
        self.drawn_text(index, cx)
    }

    /// The text of message row `index` as it is stored, while the row shows that instead of the
    /// rendered message.
    pub fn raw_text(&self, index: usize, cx: &gpui::App) -> Option<String> {
        self.raw_state(index)
            .map(|state| state.read(cx).value().to_string())
    }

    /// Whether the reasoning of message row `index` is expanded.
    pub fn is_reasoning_open(&self, index: usize) -> bool {
        self.look(index)
            .and_then(|look| look.reasoning_open)
            .unwrap_or(self.show_thinking)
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
                .shown_draft(index)
                .and_then(|shown| shown.reasoning.as_ref())
                .and(self.open.turn.draft())
                .map(|draft| draft.thought.label()),
        }
    }

    fn raw_state(&self, index: usize) -> Option<&Entity<TextareaState>> {
        self.look(index)?.raw.as_ref()
    }

    fn look(&self, index: usize) -> Option<&MessageLook> {
        self.open.looks.get(&self.message_node(index)?)
    }

    fn look_mut(&mut self, node: NodeId) -> &mut MessageLook {
        self.open.looks.entry(node).or_default()
    }

    /// The header of row `index`. The row after the last message is the reply streaming in,
    /// while there is one.
    pub fn message_header(&self, index: usize, cx: &App) -> Option<MessageHeader> {
        let draft = self.open.turn.draft();
        let (role, speaker, sent_at) = match self.messages().get(index) {
            Some(message) => (
                message.role,
                message.speaker.as_ref(),
                Some(message.sent_at.clone()),
            ),
            None => {
                let draft = draft.filter(|_| index == self.messages().len())?;
                (Role::Assistant, draft.speaker.as_ref(), None)
            }
        };
        let nobody = MessageAuthors::default();
        let shown = self.shown();
        let authors = shown.map_or(&nobody, |shown| &shown.authors);
        let author = authors.author(role, speaker);
        let picture = author
            .portrait
            .and_then(|portrait| shown?.portraits.get(&portrait.into()).cloned());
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
        self.open.turn.draft()?;
        self.drawn_text(self.messages().len(), cx)
    }

    fn drawn_text(&self, index: usize, cx: &App) -> Option<String> {
        self.open
            .rows
            .get(index)
            .and_then(|row| row.body.as_ref())
            .map(|body| body.state.read(cx).rendered_text().as_str().to_owned())
    }

    /// Where replies are requested from. Without one nothing can be sent.
    pub fn connect(&mut self, connection: Option<ChatConnection>, cx: &mut Context<Self>) {
        self.connection = connection;
        self.unavailable = None;
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Takes the connection away and shows `reason` over the composer until the next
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
        self.listing_received = true;
        let same_session =
            self.open.session.as_ref().map(|s| &s.id) == shown.as_ref().map(|s| &s.id);
        let in_a_turn = same_session && self.is_generating();
        self.chips.update(cx, |chips, cx| {
            // What a turn stores says nothing about a change the user asked for meanwhile.
            if !in_a_turn {
                chips.forget_refusal(cx);
            }
            chips.show_session(
                shown.is_some(),
                shown
                    .as_ref()
                    .is_some_and(|session| session.character_deleted),
                window,
                cx,
            );
        });
        self.branch_moved = false;
        self.close_stored_edit(window, cx);
        let mut next = None;
        if same_session {
            next = self.reloaded();
            self.show_again(shown);
        } else {
            self.drop_edit(window, cx);
            self.end_paste_offer(window, cx);
            self.change_unsent(shown.as_ref().map(|shown| shown.id.clone()), window, cx);
            self.report_unsaved_reply(window, cx);
            // What the turn left behind cannot store is still reported.
            if let Some(running) = self.open.turn.running_mut() {
                running.left.set(true);
                std::mem::replace(&mut running.events, Task::ready(())).detach();
            }
            self.chips.update(cx, |chips, cx| chips.dismiss_menu(cx));
            self.open = Open {
                session: shown,
                ..Open::default()
            };
            self.list.clear();
            self.show_active_entries(cx);
        }
        let edited = self.edited_node();
        if edited.is_some_and(|node_id| self.row_of(node_id).is_none()) {
            self.drop_edit(window, cx);
        }
        self.recount_prompt(cx);
        cx.notify();
        if let Some(asked) = next {
            self.begin(asked, window, cx);
        }
    }

    /// Shows the open session as it is stored now.
    fn show_again(&mut self, stored: Option<ShownSession>) {
        // Any message may have another text now.
        self.list.forget_heights();
        let former = std::mem::replace(&mut self.open.session, stored);
        let Some(session) = self.open.session.as_mut() else {
            return;
        };
        if session.role_problem != self.open.dismissed_role_problem {
            self.open.dismissed_role_problem = None;
        }
        let Some(former) = former else {
            return;
        };
        let draft = self.open.turn.draft();
        if let Some(speaker) = draft.and_then(|draft| draft.speaker.as_ref()) {
            let author = former.authors.author(Role::Assistant, Some(speaker));
            session
                .authors
                .add_speaker(speaker.clone(), author.name.to_owned());
        }
        if self.open.turn.running().is_some() {
            session.messages = former.messages;
        }
    }

    /// Ends the wait for the owner to show what a turn or a Save stored, and with it the reply shown
    /// as it streamed. Returns the request that waited too. A reply that is not stored yet stays:
    /// what the owner shows was stored before it.
    fn reloaded(&mut self) -> Option<Asked> {
        let (next, stored) = match &mut self.open.turn {
            TurnState::Idle | TurnState::Running(_) => return None,
            TurnState::Reloading { next, .. } => (next.take(), true),
            TurnState::Unsaved { next, progress, .. } => {
                (next.take(), *progress == Progress::Stored)
            }
        };
        if stored {
            self.open.turn = TurnState::Idle;
        }
        next
    }

    /// Stops waiting for the owner to show what a generation stored, because the owner could not
    /// read it, and starts a request queued behind the generation.
    pub fn reload_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listing_received = true;
        self.branch_moved = false;
        self.close_stored_edit(window, cx);
        if let Some(asked) = self.reloaded() {
            self.begin(asked, window, cx);
        }
        cx.notify();
    }

    /// Shows `message` over the composer, as the failure of something the user did that never
    /// reached the model. Over a reply that is not stored it is a note, so that the reason and the
    /// Save of that reply stay.
    pub fn show_error(&mut self, message: String, cx: &mut Context<Self>) {
        if self.is_draft_unsaved() {
            self.show_note(message, cx);
            return;
        }
        self.open.failure = Some(Failure::plain(message, None));
        cx.notify();
    }

    /// Does what submitting the composer does, for the draft that waited for a session.
    pub(crate) fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let decided = self.submitting(&self.composer.read(cx).value(), cx);
        self.act(decided, window, cx);
    }

    fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Setting the value is no change the draft reports.
        self.end_paste_offer(window, cx);
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.drawer = None;
        self.open.note = None;
        self.recount_prompt(cx);
        cx.notify();
    }

    /// Sends `text`, which is stored as given, once nothing holds it. During an edit the text and
    /// files are the edited message's new version, and the draft the edit set aside comes back. A
    /// `mention` chip in the draft makes the send a forced turn of its member, which posts nothing
    /// when the chip is all the text there is; the files attached then stay in the composer. With no
    /// session open the owner is asked for one, and the draft stays until the owner submits it there.
    fn send_message(
        &mut self,
        text: String,
        mention: Option<mention_chip::DraftMention>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open.session.is_none() {
            cx.emit(ChatViewEvent::StartSession);
            return;
        }
        let ask = self.composed_ask(text, mention.as_ref());
        if !self.end_composer_edit(window, cx) {
            if let Ask::Send { .. } = ask {
                self.attachments.clear();
            }
            self.clear_composer(window, cx);
        }
        let request = Request {
            ask,
            mention: mention.map(|mention| mention.range),
        };
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        self.start(request, window, cx);
    }

    /// What submitting the composer asks for when `text` is the message it holds, with the files
    /// read so far: the edit open in it, a turn of the member its `mention` names, which posts
    /// nothing when the mention is all the text there is, or a message for the chat to answer.
    fn composed_ask(&self, text: String, mention: Option<&mention_chip::DraftMention>) -> Ask {
        let speaker = mention.map(|mention| mention.speaker.clone());
        match self.composer_edit_node() {
            Some(node_id) => Ask::Edit {
                node_id,
                text,
                attachments: self.attachments.attachments(),
            },
            None if mention.is_some_and(|mention| !mention.posts) => Ask::Answer { speaker },
            None => Ask::Send {
                text,
                attachments: self.attachments.attachments(),
                speaker,
            },
        }
    }

    /// The turn that submitting what is composed would run now, which is what is counted and
    /// previewed: one that posts no text while the composer holds none or a command. `None`
    /// without a shown session.
    fn composed_turn(&self, cx: &App) -> Option<Turn> {
        let composed = self.composer.read(cx).value();
        let text = message_text(&composed);
        let mention = self.draft_mention(&composed, text, cx);
        Some(Turn {
            session_id: self.open.session.as_ref()?.id.clone(),
            ask: self.composed_ask(text.to_owned(), mention.as_ref()),
            overrides: TurnOverrides::default(),
            storing: Storing::MessageFirst,
        })
    }

    /// What asks again for the last reply, or for the answer to the last message when it has none.
    /// `None` when there is neither.
    fn last_reply_again(&self) -> Option<Ask> {
        match self.messages().last()? {
            ChatMessage {
                role: Role::Assistant,
                node_id: Some(node_id),
                ..
            } => Some(Ask::RetryReply(*node_id)),
            ChatMessage {
                role: Role::User, ..
            } => Some(Ask::Answer { speaker: None }),
            _ => None,
        }
    }

    /// Who answers in the open session: its group's cast, or one reply.
    fn answerer(&self) -> Answerer {
        match self.speaker_mode() {
            Some(_) => Answerer::Cast,
            None => Answerer::Solo,
        }
    }

    /// How the open group picks its next speaker; `None` outside a group.
    fn speaker_mode(&self) -> Option<ChatMode> {
        self.open.session.as_ref()?.speaker_mode
    }

    /// Whether every character of the open session is a deleted character, which leaves it
    /// unable to ask for a reply until another character is chosen.
    pub(super) fn character_deleted(&self, cx: &App) -> bool {
        self.chips.read(cx).character_deleted()
    }

    /// Asks again for the reply that failed, without sending its message twice.
    pub fn retry_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ask) = self.open.failure.as_ref().and_then(|it| it.retry.clone()) {
            self.begin(ask.into(), window, cx);
        }
    }

    /// Asks the model for what `asked` says, after ending the generation in progress. What that one
    /// posted stays stored, and so does what it had received, as a branch. Says why not when
    /// something holds it.
    fn begin(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(blocked) = self.holds_request(cx) {
            return self.refuse(blocked, cx);
        }
        match &mut self.open.turn {
            TurnState::Running(running) => {
                running.stop.stop();
                running.next = Some(asked);
            }
            TurnState::Reloading { next, .. } => *next = Some(asked),
            TurnState::Idle | TurnState::Unsaved { .. } => {
                let request = match asked {
                    Asked::Request(request) => Some(request),
                    Asked::LastReply => self
                        .last_reply_again()
                        .map(|ask| Request { ask, mention: None }),
                };
                match request {
                    Some(request) => self.start(request, window, cx),
                    None => self.refuse(Blocked::NothingToRetry, cx),
                }
            }
        }
    }

    /// Shows what `ask` will leave on screen before it is stored: the messages it replaces are
    /// gone, and a message that was sent or edited is shown as it will be once stored.
    fn show_pending(&mut self, ask: &Ask) {
        let Some(shown) = self.open.session.as_mut() else {
            return;
        };
        if let Ask::RetryReply(node_id) | Ask::Edit { node_id, .. } = ask
            && let Some(position) = shown
                .messages
                .iter()
                .position(|message| message.node_id == Some(*node_id))
        {
            shown.messages.truncate(position);
        }
        match ask {
            Ask::Send {
                text, attachments, ..
            }
            | Ask::Edit {
                text, attachments, ..
            } => {
                let names = shown.authors.role_names(Role::User, None);
                let mut pending =
                    ChatMessage::pending(Role::User, text, &self.display, names.as_ref());
                pending.attachments = attachments.iter().map(AttachedFile::of).collect();
                shown.messages.push(pending);
            }
            Ask::Continue => {
                shown
                    .messages
                    .pop_if(|message| message.role == Role::Assistant);
            }
            Ask::RetryReply(_) | Ask::Answer { .. } => {}
        }
    }

    fn start(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(connection)) = (&self.open.session, self.connection.clone()) else {
            return;
        };
        let session_id = shown.id.clone();
        let before = shown.messages.clone();
        self.open.failure = None;
        self.open.note = None;
        self.open.asking_who_speaks = false;
        self.open.who_speaks_room = px(0.);
        self.report_unsaved_reply(window, cx);
        let draft = self.first_draft(&request.ask);
        self.follow_end();
        if self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.composer_focus(cx), cx);
        }
        self.show_pending(&request.ask);

        let stop = StopHandle::default();
        let turn = Turn {
            session_id,
            ask: request.ask.clone(),
            overrides: TurnOverrides::default(),
            storing: Storing::MessageFirst,
        };
        let turn_stop = stop.clone();
        let last_write = self.last_write.clone();
        let lane = self.open.lane.clone();
        // Held until nothing of the turn is left to store, even once nobody follows it.
        let in_flight = self.in_flight.guard();
        let connection_guard = in_flight.clone();
        // It runs whether or not the view is there to follow it, so what it posts is stored.
        let started = tokio_bridge::spawn_blocking(cx, move || {
            if let Some(write) = last_write {
                write.wait();
            }
            let context = ChatContext {
                connection_guard: Some(connection_guard),
                ..connection.read_context()?
            };
            let display = Arc::new(DisplaySettings::of_turn(&context));
            let (work, events) = run_turn(context, turn, lane, turn_stop);
            tokio::spawn(async move {
                let _in_flight = in_flight;
                work.await;
            });
            anyhow::Ok((display, events))
        });
        let left = Rc::new(Cell::new(false));
        let (is_left, ask) = (left.clone(), request.ask.clone());
        let events = cx.spawn_in(window, async move |this, cx| {
            let started = started.await.map_err(anyhow::Error::from).flatten();
            let events = this.update_in(cx, |view, window, cx| match started {
                Ok((display, events)) => {
                    if !is_left.get() {
                        view.adopt_turn_display(display, cx);
                    }
                    Some(events)
                }
                Err(error) if is_left.get() => {
                    turn::report_not_sent(&ask, &format!("{error:#}"), window, cx);
                    None
                }
                Err(error) => {
                    view.request_refused(format!("{error:#}"), window, cx);
                    None
                }
            });
            let Ok(Some(mut events)) = events else {
                return;
            };
            while let Some(event) = events.recv().await {
                let applied = this.update_in(cx, |view, window, cx| {
                    if is_left.get() {
                        turn::report_if_lost(&ask, &event, window, cx);
                    } else {
                        view.apply(event, window, cx);
                    }
                });
                if applied.is_err() {
                    return;
                }
            }
            if !is_left.get() {
                this.update(cx, |view, cx| view.ended_without_result(cx))
                    .ok();
            }
        });
        self.open.turn = TurnState::Running(Box::new(Running {
            stop,
            request,
            before,
            started_at: cx.background_executor().now(),
            posted: false,
            replies: 0,
            draft,
            next: None,
            _in_flight: self.in_flight.guard(),
            events,
            left,
            _tick: Self::tick_status(cx),
        }));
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

    /// Acts on what the line over the composer says is under way: a Summary that is being asked
    /// for is cancelled and the request goes on without one; otherwise the generation ends, and the
    /// partial reply is kept as a branch.
    pub fn stop_generation(&self) {
        let Some(running) = self.open.turn.running() else {
            return;
        };
        if self.open.summarizing {
            running.stop.cancel_summary();
            if let Some(condensing) = &self.open.condensing {
                condensing.stop.stop();
            }
        } else {
            running.stop.stop();
        }
    }

    /// Stops the request in progress for a window that closes, with nothing more asked of the
    /// model: what the user asked for is still stored, and so is what arrived of the reply.
    /// Returns what is over once that is stored, or on screen when it could not be, turns of
    /// sessions no longer shown included, or `None` when nothing is under way.
    pub(crate) fn finish_for_close(&mut self) -> Option<InFlight> {
        self.end_generation();
        let in_flight = self.take_in_flight();
        in_flight.is_running().then_some(in_flight)
    }

    /// Ends the request in progress whatever it is doing: from then on it waits for nothing but the
    /// database.
    pub(crate) fn end_generation(&self) {
        if let Some(running) = self.open.turn.running() {
            running.stop.stop();
        }
    }

    /// [`Self::finish_for_close`] for an app that quits without waiting for the window, whose
    /// views go away at once.
    pub(crate) fn finish_for_quit(&mut self) -> InFlight {
        self.open.turn = TurnState::Idle;
        self.take_in_flight()
    }

    /// The request never reached storage, so there is no stored message to retry. The messages
    /// are shown as they were before the request, a message that was not stored goes back to
    /// the composer with its attachments, and an edited message back to the composer as an edit,
    /// instead of being lost. The text of a message that finds another begun there is reported. No
    /// edit can have been opened there meanwhile: Edit is offered again once what the request
    /// posts is stored.
    fn request_refused(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(running) = self.open.turn.running_mut() else {
            return;
        };
        let Request { ask, mention } = running.request.clone();
        if let Some(shown) = self.open.session.as_mut() {
            shown.messages = std::mem::take(&mut running.before);
        }
        let composer_taken = !self.composer.read(cx).value().is_empty();
        if composer_taken && matches!(ask, Ask::Send { .. }) {
            turn::report_not_sent(&ask, &message, window, cx);
        }
        match ask {
            Ask::Send {
                text,
                attachments,
                speaker,
            } => {
                let chip = speaker.as_ref().zip(mention);
                self.return_refused_send(&text, attachments, chip, window, cx);
            }
            Ask::Edit {
                node_id,
                text,
                attachments,
            } => {
                self.begin_composer_edit(node_id, text, window, cx);
                self.restore_attachments(attachments, cx);
            }
            Ask::Answer { .. } | Ask::RetryReply(_) | Ask::Continue => {}
        }
        self.open.failure = Some(Failure::plain(message, None));
        self.finish_generation(cx);
    }

    /// Puts a refused message back in the composer with its files, ahead of those attached
    /// meanwhile. Its text goes back only where the draft is empty, so nothing typed meanwhile is
    /// lost, with the mention `chip` of a forced turn, its member and where its name is, as it was
    /// typed. A chip that cannot be placed again is reported under the messages, and its name goes
    /// back as plain text.
    fn return_refused_send(
        &mut self,
        text: &str,
        attachments: Vec<Attachment>,
        chip: Option<(&CharacterId, Range<usize>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer.read(cx).value().is_empty() {
            let (content, unplaced) = match mention_chip::with_chip(text, chip) {
                Ok(content) => (content, None),
                Err(error) => (
                    InputContent::new(text.to_owned()),
                    Some(error_chain(&error)),
                ),
            };
            self.composer
                .update(cx, |composer, cx| composer.set_value(content, window, cx));
            self.draft_changed(cx);
            // Last, as a change of the draft takes the note away.
            if let Some(error) = unplaced {
                tracing::warn!(error = %error, "chat_view.mention_chip_restore");
                self.show_note(format!("The mention could not be restored: {error}"), cx);
            }
        }
        self.restore_attachments(attachments, cx);
        self.recount_prompt(cx);
    }

    fn restore_attachments(&mut self, attachments: Vec<Attachment>, cx: &mut Context<Self>) {
        self.attachments.restore(
            attachments,
            || cx.focus_handle().tab_stop(true),
            self.files.per_message_bytes,
        );
    }

    /// Gives the World books chip the Active entries of the shown session's last prompt sent.
    fn show_active_entries(&mut self, cx: &mut Context<Self>) {
        let active = self
            .shown()
            .and_then(|shown| self.active_entries.get(&shown.id))
            .cloned()
            .unwrap_or_default();
        self.chips
            .update(cx, |chips, cx| chips.show_active_entries(active, cx));
    }

    /// Ends the turn and asks the owner to show what it stored, keeping the reply on screen until it
    /// does.
    fn finish_generation(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = self.open.turn.running_mut() {
            let (draft, next) = (running.draft.take(), running.next.take());
            self.open.turn = TurnState::Reloading { draft, next };
        }
        cx.emit(ChatViewEvent::Settled);
        cx.notify();
    }

    fn message_node(&self, index: usize) -> Option<NodeId> {
        self.messages()
            .get(index)
            .and_then(|message| message.node_id)
    }

    fn switch_branch(
        &mut self,
        index: usize,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_generating() {
            return;
        }
        if let Some(blocked) = self.holds_place(cx) {
            return self.refuse(blocked, cx);
        }
        if let Some(node_id) = self.message_node(index) {
            self.hold_row(index);
            self.leave_branch(window, cx);
            cx.emit(ChatViewEvent::SwitchBranch { node_id, direction });
        }
    }

    /// Drops what belongs to the Branch on screen before the stored path moves away from it. An
    /// edit that has changed meanwhile stays for as long as its message is shown.
    fn leave_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open
            .editing
            .take_if(|editing| editing.unsaved_text(cx).is_none());
        // A reply that failed or could not be stored answers the branch on screen, not the next
        // one.
        self.open.failure = None;
        self.report_unsaved_reply(window, cx);
        match &mut self.open.turn {
            TurnState::Idle | TurnState::Running(_) => {}
            TurnState::Reloading { draft, .. } => *draft = None,
            TurnState::Unsaved { .. } => self.open.turn = TurnState::Idle,
        }
    }

    /// What a jump to message `node` of the shown session may do. While a reply generates or is
    /// saved, or an edit is open, it may not move the stored path, as the Branch controls may not:
    /// a message on the Branch shown is revealed instead, as
    /// [`reveal_message`](Self::reveal_message) reveals it, and any other is refused.
    pub(crate) fn make_way_for_jump(
        &mut self,
        node: NodeId,
        first_match: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> JumpInShown {
        let held = if self.is_generating() || self.open.turn.is_saving_reply() {
            UnopenedHit::ReplyGenerating
        } else if self.has_unsaved_edit(cx) {
            UnopenedHit::EditOpen
        } else {
            return JumpInShown::Store;
        };
        if self.reveal_message(node, first_match, window, cx) {
            JumpInShown::Revealed
        } else {
            JumpInShown::Refused(held)
        }
    }

    /// Drops what belonged to the Branch on screen, as a Branch switch does, unless the jump that
    /// stored `head` as the end of the shown session's path left it on that Branch.
    pub(crate) fn jumped(&mut self, head: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let stayed = self
            .row_of(head)
            .is_some_and(|row| row + 1 == self.messages().len());
        if !stayed {
            self.leave_branch(window, cx);
            cx.notify();
        }
    }

    fn fork_message(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(node_id) = self.message_node(index) {
            cx.emit(ChatViewEvent::Fork { node_id });
        }
    }

    fn retry_message(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(node_id) = self.message_node(index) {
            self.begin(Ask::RetryReply(node_id).into(), window, cx);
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
        self.hold_row(index);
        let raw = &mut self.look_mut(node_id).raw;
        if raw.take().is_none() {
            *raw = Some(cx.new(|cx| {
                let mut state = TextareaState::new(window, cx).auto_grow(1, RAW_MAX_ROWS);
                state.set_value(stored, window, cx);
                state
            }));
        }
        cx.notify();
    }

    fn toggle_reasoning(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(node_id) = self.message_node(index) else {
            return;
        };
        self.hold_row(index);
        let open = self.is_reasoning_open(index);
        self.look_mut(node_id).reasoning_open = Some(!open);
        cx.notify();
    }

    /// The reply streaming in as it was last drawn, when its row is `index`.
    fn shown_draft(&self, index: usize) -> Option<&ShownMessage> {
        let draft = self.open.turn.draft()?;
        draft
            .shown
            .as_ref()
            .filter(|_| index == self.messages().len())
    }

    fn toggle_draft_reasoning(&mut self, cx: &mut Context<Self>) {
        self.hold_row(self.messages().len());
        let show_thinking = self.show_thinking;
        if let Some(draft) = self.open.turn.draft_mut() {
            draft.reasoning_open = Some(!draft.reasoning_open.unwrap_or(show_thinking));
            cx.notify();
        }
    }

    /// Copies the text of row `index`, which for the streaming reply is what has arrived.
    fn copy_message(&mut self, index: usize, cx: &mut Context<Self>) {
        let streaming = self.shown_draft(index).map(|draft| &draft.text);
        let stored = self.messages().get(index).map(|message| &message.text);
        if let Some(text) = stored.or(streaming) {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            self.confirm_copy(index, Copied::Message, cx);
        }
    }

    fn hover_row(&mut self, index: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.open.hovered_row = Some(index);
        } else if self.open.hovered_row == Some(index) {
            self.open.hovered_row = None;
        } else {
            return;
        }
        cx.notify();
    }

    /// When a row that has the focus, or that an open menu would give it back to, is gone, the
    /// menu closes and the list takes the focus. Runs on every change of the view, before the
    /// rows are drawn and while the gone rows still hold their focus handles.
    fn keep_focus_on_drawn_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kept) = self.changed_rows() else {
            return;
        };
        let menu_returns_to = self.row_menu.read(cx).returns_focus_to().cloned();
        let focus_goes_with_a_row = self.open.rows.iter().enumerate().any(|(place, row)| {
            let focused = row.focus.contains_focused(window, cx)
                || menu_returns_to
                    .as_ref()
                    .is_some_and(|target| row.focus.contains(target, window));
            focused && !kept.contains(&Some(place))
        });
        if focus_goes_with_a_row {
            self.row_menu.update(cx, |menu, cx| menu.close(cx));
            window.focus(&self.focus_handle, cx);
        }
    }

    /// Stop becomes a Send that cannot be pressed when the reply ends without a draft in the
    /// composer. The composer then takes the focus, since the button answers no key.
    fn keep_focus_off_disabled_send(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_focused(window)
            && !self.is_generating()
            && self.send_unavailable_reason(cx).is_some()
        {
            window.focus(&self.composer_focus(cx), cx);
        }
    }

    /// Opens message row `index` for editing. One edit is open at a time: another that changed
    /// keeps its place, and one that did not is closed.
    fn open_editor(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(role) = self.messages().get(index).map(|message| message.role) else {
            return;
        };
        if let Some(blocked) = self.changed_edit(cx) {
            return self.refuse(blocked, cx);
        }
        self.hold_row(index);
        if role == Role::User {
            // Edit is offered only with a connection, which counts the files the edit keeps.
            if let Some(connection) = self.connection.clone() {
                self.open.editing = None;
                self.open_composer_edit(index, &connection, window, cx);
            }
        } else {
            self.end_composer_edit(window, cx);
            self.open_row_editor(index, window, cx);
        }
    }

    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        self.open.note = None;
        self.open.refused = None;
        self.drop_stale_paste_offer(cx);
        // Whether Send is enabled follows the text.
        self.list_drawer(Beneath::Typed, cx);
        self.hide_who_speaks_next_for_typing(cx);
        self.recount_prompt(cx);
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
        if self.connection.is_none() || self.open.session.is_none() {
            self.open.count_task = None;
            self.open.prompt_tokens = None;
            self.open.context_limit = None;
            return;
        }
        self.open.count_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COUNT_DEBOUNCE).await;
            // The state from before the probe this asks for, which resets it: a tokenizer that has
            // failed is not asked again until a probe answers.
            let Ok((tokenizer, Some(read))) = this.update(cx, |view, cx| {
                let tokenizer = view.tokenizer_state;
                if tokenizer == TokenizerState::Failed {
                    cx.emit(ChatViewEvent::TokenizerFailed);
                }
                (tokenizer, view.read_next_prompt(cx))
            }) else {
                return;
            };
            let prompt = match read.await {
                Ok(Ok(prompt)) => prompt,
                Ok(Err(error)) => {
                    tracing::warn!(error = %error_chain(&error), "chat_view.prompt_read");
                    this.update(cx, |view, cx| {
                        view.open.prompt_tokens = None;
                        view.open.context_limit = None;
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
                let last_drop = view.open.last_drop;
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
                        // A probe may have failed during this count, which an answer must not hide.
                        if counted.state == TokenizerState::Failed {
                            view.tokenizer_failed();
                        }
                        view.open.last_drop = counted.dropped;
                        view.open.prompt_tokens = Some(counted.count);
                        view.open.context_limit = Some(context_limit);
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

    /// Hands over the work on the database begun so far, to be waited for. Condensing on its own is
    /// stopped first, so that the wait is for the database and not for the model. Disconnect first
    /// when no further work may open the database.
    pub(crate) fn take_in_flight(&mut self) -> InFlight {
        if let Some(condensing) = &self.open.condensing {
            condensing.stop.stop();
        }
        std::mem::take(&mut self.in_flight)
    }

    /// Reads, off the foreground, what the next prompt would be built from.
    fn read_next_prompt(
        &self,
        cx: &App,
    ) -> Option<impl Future<Output = Result<Result<NextPrompt, ChatError>, TokioBridgeError>> + use<>>
    {
        let connection = self.connection.clone()?;
        let turn = self.composed_turn(cx)?;
        let reading = self.in_flight.guard();
        Some(tokio_bridge::spawn_blocking(cx, move || {
            let _reading = reading;
            let context = connection.read_context()?;
            read_prompt(&context, &turn)
        }))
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
        cx.notify();
    }

    /// Enter does what [`Self::enter_does`] says, unless it is the one that adds a line, which is
    /// left to the text area.
    fn enter_in_composer(&mut self, enter: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if enter.secondary || enter.shift != self.send_with_enter {
            self.act(self.enter_does(cx), window, cx);
            cx.stop_propagation();
        }
    }

    fn tab_in_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(accept) = self.highlighted(|row| &row.tab) {
            self.accept(accept, window, cx);
            cx.stop_propagation();
        }
    }

    /// The row of stored message `node`, or of the message that file snapshot `node` is attached
    /// to, when the shown branch holds it.
    fn row_of(&self, node: NodeId) -> Option<usize> {
        self.messages().iter().position(|message| {
            message.node_id == Some(node)
                || message
                    .attachments
                    .iter()
                    .any(|file| file.node_id == Some(node))
        })
    }

    /// Gives the row of stored message `node` the keyboard focus and scrolls it to the top of the
    /// transcript without following the end, as a jump to a search hit does. A file snapshot's
    /// row is the one it is attached to. When `first_match`, a byte offset in the message's
    /// stored text, lies inside its reasoning, the reasoning is expanded; otherwise its toggle is
    /// left as it was. Returns whether the shown branch holds the message.
    pub(crate) fn reveal_message(
        &mut self,
        node: NodeId,
        first_match: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.row_of(node) else {
            return false;
        };
        let message = &self.messages()[index];
        let names = self.open.session.as_ref().and_then(|shown| {
            shown
                .authors
                .role_names(message.role, message.speaker.as_ref())
        });
        let match_in_reasoning = message.node_id == Some(node)
            && message.reasoning.is_some()
            && first_match.is_some_and(|offset| {
                self.display.reasoning_holds(
                    message.role,
                    &message.stored_text,
                    offset,
                    names.as_ref(),
                )
            });
        if match_in_reasoning {
            self.look_mut(node).reasoning_open = Some(true);
        }
        self.sync_rows(cx);
        window.focus(&self.open.rows[index].focus, cx);
        self.reveal(Reveal::AtTop(index));
        cx.notify();
        true
    }

    fn move_message(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .open
            .rows
            .iter()
            .position(|row| row.focus.contains_focused(window, cx));
        let Some(index) = cursor_step(current, self.open.rows.len(), direction) else {
            cx.propagate();
            return;
        };
        window.focus(&self.open.rows[index].focus, cx);
        if !self.holds_in_view(index) {
            self.reveal(Reveal::Nearest(index));
        }
        cx.notify();
    }

    fn on_start_screen(&self) -> bool {
        self.open.session.is_none()
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.listing_received {
            // The composer has the focus already, and keys reach the app only through a place in
            // the tree.
            return v_flex().size_full().track_focus(&self.composer_focus(cx));
        }
        if !cx.has_active_drag() {
            self.file_drag_over_composer = false;
        }
        self.sync_rows(cx);
        self.sync_draft();
        self.note_focused_row(window, cx);
        self.drop_stale_hold(window);
        self.show_reached(window, cx);
        let held = self.held_row(window, cx);
        let (rail, drawn_rail) = self.prompt_rail(cx).unzip();
        let view = cx.entity();
        let rows = gpui::list(self.list.state.clone(), {
            let view = view.clone();
            move |item, window, cx| view.update(cx, |view, cx| view.list_item(item, window, cx))
        })
        .flex_1()
        .min_h_0();
        let list = self
            .list
            .shows_what_tab_reaches(v_flex().id("chat-message-list"))
            .role(gpui::Role::Log)
            .aria_label("Messages")
            .track_focus(&self.focus_handle)
            .key_context(MESSAGES_CONTEXT)
            .map(|element| theme::focus_ring(element, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .rounded(cx.theme().radius)
            .on_action(cx.listener(|view, _: &PreviousItem, window, cx| {
                view.move_message(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|view, _: &NextItem, window, cx| {
                view.move_message(CursorDirection::Next, window, cx);
            }))
            .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
            .relative()
            .flex_1()
            .min_h_0()
            .on_scroll(cx.listener(|_, _: &ScrollEvent, window, cx| {
                // The list's own handler has or has not moved it yet, depending on dispatch
                // order, so look after the event is fully handled.
                cx.defer_in(window, |view, _, _| view.list_scrolled());
            }))
            .child(rows)
            .child(after_the_list(view.clone(), drawn_rail));

        // The rail lies over the list rather than in it, so that it does not scroll with the rows.
        let list = v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        view.update(cx, |view, cx| {
                            view.keep_place(held.as_ref(), bounds, window, cx);
                        });
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(list)
            .children(rail)
            .when(self.on_start_screen(), |list| {
                list.flex_none()
                    .h(gpui::relative(0.5))
                    .mb(-composer::start_card_height(window) / 2.)
            });

        let unavailable = self.unavailable.clone().map(|reason| {
            div()
                .id(UNAVAILABLE_SELECTOR)
                .debug_selector(|| UNAVAILABLE_SELECTOR.to_owned())
                .mb_2()
                .min_h_0()
                .max_h(window.line_height() * UNAVAILABLE_LINES)
                .overflow_y_scroll()
                .text_color(cx.theme().danger)
                .child(reason)
        });
        let docked = self.docked_element(window, cx);

        // What is docked under the messages keeps its own padding, apart from the lane's.
        let dock = v_flex()
            .debug_selector(|| DOCK_SELECTOR.to_owned())
            .px(DOCK_PADDING_X)
            .pb(DOCK_PADDING_BOTTOM)
            .child(self.composer_area(unavailable, docked, window, cx));
        // As wide as the list's content, so that the dock and the rows share one column.
        let dock = v_flex()
            .px(theme::FOCUS_RING_WIDTH)
            .child(message_row::centered_column(dock, self.chat_width));

        v_flex()
            .debug_selector(|| CHAT_SELECTOR.to_owned())
            .size_full()
            .child(self.row_menu.clone())
            .on_action(cx.listener(|view, _: &Escape, window, cx| {
                if view.open.editing.is_some() {
                    view.cancel_edit(window, cx);
                } else if view.is_generating() {
                    view.stop_generation();
                } else {
                    cx.propagate();
                }
            }))
            .child(list)
            .child(dock)
    }
}

/// What is done once the messages are laid out, ahead of painting them. It draws the rows that have
/// to be drawn, and that the list left out, out of view under it. `rail` is what this
/// frame drew of the prompt rail.
fn after_the_list(view: Entity<ChatView>, rail: Option<RailLayout>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, cx| {
            let mut kept = view.update(cx, |view, cx| {
                view.list_laid_out(window, cx);
                view.kept_rows_not_drawn(window, cx)
            });
            let space = gpui::size(bounds.size.width.into(), AvailableSpace::MinContent);
            for row in &mut kept {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    row.prepaint_as_root(bounds.bottom_left(), space, window, cx);
                });
            }
            view.update(cx, |view, cx| {
                view.keep_caret_in_view(window, cx);
                view.keep_rail_in_step(rail.as_ref(), window, cx);
            });
            kept
        },
        |bounds, kept, window, cx| {
            for mut row in kept {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    row.paint(window, cx);
                });
            }
        },
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
mod tests {
    use adamantine_app::chat::turn::TurnEvent;
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    #[test]
    fn a_duration_from_a_minute_on_is_in_minutes_and_seconds() {
        for (seconds, shown) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m 0s"),
            (125, "2m 5s"),
            (3600, "60m 0s"),
        ] {
            assert_eq!(duration_label(seconds), shown);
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
            chat.show(Some(session("session", messages)), window, cx);
        });
        (chat, visual)
    }

    fn session(id: &str, messages: Vec<ChatMessage>) -> ShownSession {
        ShownSession {
            id: id.to_owned(),
            name: "Session".to_owned(),
            message_count: messages.len(),
            messages,
            authors: MessageAuthors::default(),
            portraits: HashMap::new(),
            speaker_mode: None,
            next_speaker: NextSpeaker::Nobody,
            character_deleted: false,
            role_problem: None,
        }
    }

    #[gpui::test]
    fn a_message_typed_on_the_start_screen_goes_only_into_the_session_created_from_it(
        cx: &mut TestAppContext,
    ) {
        let (chat, visual) = chat_showing(Vec::new(), cx);
        chat.update_in(visual, |chat, window, cx| {
            chat.compose("Its own", PendingAttachments::default(), window, cx);
            chat.show(None, window, cx);
            chat.compose("Typed in none", PendingAttachments::default(), window, cx);

            chat.show(Some(session("session", Vec::new())), window, cx);
            assert_eq!(chat.composer_text(cx), "Its own");

            chat.show(Some(session("other", Vec::new())), window, cx);
            assert_eq!(chat.composer_text(cx), "");

            chat.show(None, window, cx);
            chat.send_start_draft_to("left".to_owned());
            chat.keep_start_draft();
            chat.show(Some(session("left", Vec::new())), window, cx);
            assert_eq!(chat.composer_text(cx), "");

            chat.send_start_draft_to("created".to_owned());
            chat.show(Some(session("created", Vec::new())), window, cx);
            assert_eq!(chat.composer_text(cx), "Typed in none");

            chat.show(None, window, cx);
            assert_eq!(chat.composer_text(cx), "");
        });
    }

    #[gpui::test]
    fn a_mention_that_cannot_be_put_back_is_said_until_the_draft_changes(cx: &mut TestAppContext) {
        let (chat, visual) = chat_showing(Vec::new(), cx);
        chat.update_in(visual, |chat, window, cx| {
            let speaker = CharacterId::generate();
            chat.return_refused_send("Alice", Vec::new(), Some((&speaker, 3..9)), window, cx);

            assert_eq!(chat.composer_text(cx), "Alice");
            let said = chat.note().expect("the note shows");
            assert!(
                said.starts_with("The mention could not be restored: "),
                "{said}"
            );

            chat.draft_changed(cx);
            assert_eq!(chat.note(), None);
        });
    }

    #[gpui::test]
    fn a_refused_file_alone_is_no_lost_message(cx: &mut TestAppContext) {
        let (chat, visual) = chat_showing(Vec::new(), cx);
        chat.update_in(visual, |chat, window, cx| {
            chat.files_of(&Some("gone".to_owned()))
                .refuse("Could not open the file dialog".to_owned());

            assert_eq!(chat.keep_only(&["session"], None, window, cx), []);
        });
    }

    #[gpui::test]
    fn only_the_active_entries_of_sessions_still_listed_are_kept(cx: &mut TestAppContext) {
        let (chat, visual) = chat_showing(Vec::new(), cx);
        chat.update_in(visual, |chat, window, cx| {
            chat.apply(
                TurnEvent::PromptSent {
                    activations: Vec::new(),
                },
                window,
                cx,
            );
            chat.active_entries.insert("deleted".to_owned(), Vec::new());
        });

        chat.update_in(visual, |chat, window, cx| {
            chat.keep_only(&["session", "never sent"], None, window, cx);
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
    fn a_list_is_at_the_bottom_within_the_tolerance_of_its_end_or_when_it_fits() {
        for (offset_y, max_offset_y, expected) in [
            (-150.0, 400.0, false),
            (-399.0, 400.0, true),
            (-400.0, 400.0, true),
            (0.0, 0.0, true),
        ] {
            assert_eq!(at_bottom(offset_y, max_offset_y), expected, "{offset_y}");
        }
    }
}
