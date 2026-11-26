//! The chat pane: the open session's messages, the reply as it streams in, the composer and the
//! input token estimate.
//!
//! The view owns what it shows and talks to the application crate's chat operations itself. It
//! reports [`ChatViewEvent::Settled`] when a generation has ended so the owner can reload the
//! stored session and hand it back through [`ChatView::show`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::branches::{self, Direction, EditOutcome};
use adamantine_app::chat::{self, ChatContext, ChatError, ChatEvent, Generation, StopHandle};
use adamantine_app::data_dir::Database;
use adamantine_app::display::{DisplaySettings, ShownMessage, shown_branch};
use adamantine_app::prompt::RoleNames;
use adamantine_app::token_estimate::TokenEstimator;
use adamantine_core::commands::{self, CommandInfo, Input};
use adamantine_core::session::{NodeId, Role, Session};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Div, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement, Render,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Subscription,
    Task, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::collapsible::Collapsible;
use gpui_component::input::{
    Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Position, Textarea, TextareaState,
};
use gpui_component::text::{TextView, TextViewState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};

use crate::command_suggestions::{Acceptance, Suggestions};
use crate::keyboard::{CursorDirection, NextItem, PreviousItem, cursor_index};
use crate::line_breaks::keep_line_breaks;
use crate::links::open_link;
use crate::panes::{CHAT_HEADING, CHAT_SELECTOR, pane};
use crate::tokio_bridge;

pub const MESSAGE_LIST_SELECTOR: &str = "chat-messages";
pub const DRAFT_SELECTOR: &str = "chat-draft";
pub const COMPOSER_SELECTOR: &str = "chat-composer";
pub const RETRY_SELECTOR: &str = "chat-retry";
pub const SEND_SELECTOR: &str = "chat-send";
pub const STOP_SELECTOR: &str = "chat-stop";
pub const CHAT_ERROR_SELECTOR: &str = "chat-error";
pub const UNAVAILABLE_SELECTOR: &str = "chat-unavailable";
pub const TOKEN_ESTIMATE_SELECTOR: &str = "chat-token-estimate";
pub const DRAFT_BODY_SELECTOR: &str = "chat-draft-body";
pub const DRAFT_REASONING_TOGGLE_SELECTOR: &str = "chat-draft-reasoning";
pub const DRAFT_REASONING_BODY_SELECTOR: &str = "chat-draft-reasoning-body";
pub const EDITOR_SELECTOR: &str = "chat-edit-editor";
pub const EDIT_SAVE_SELECTOR: &str = "chat-edit-save";
/// The inline note a slash command leaves under the messages.
pub const COMMAND_NOTE_SELECTOR: &str = "chat-command-note";
pub const SUGGESTIONS_SELECTOR: &str = "chat-command-suggestions";

/// Names the suggestion row of the command called `name` (with its slash).
pub fn suggestion_selector(name: &str) -> String {
    format!("chat-command-suggestion-{name}")
}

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

/// Names the "Reasoning" toggle of a message row that has reasoning.
pub fn reasoning_toggle_selector(index: usize) -> String {
    format!("chat-message-{index}-reasoning")
}

/// Names the reasoning text of a message row, which is only laid out while it is expanded.
pub fn reasoning_body_selector(index: usize) -> String {
    format!("chat-message-{index}-reasoning-body")
}

pub fn retry_row_selector(index: usize) -> String {
    format!("chat-message-{index}-retry")
}

pub fn edit_selector(index: usize) -> String {
    format!("chat-message-{index}-edit")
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

/// Names the "i/n" branch indicator of a message row, shown when the message has siblings.
pub fn branch_indicator_selector(index: usize) -> String {
    format!("chat-message-{index}-branch")
}

/// Typing pauses this long before the token estimate is requested, so a burst of keystrokes costs
/// one tokenize request.
const ESTIMATE_DEBOUNCE: Duration = Duration::from_millis(300);
const COMPOSER_MAX_ROWS: usize = 8;
const RAW_MAX_ROWS: usize = 30;
const REASONING_LABEL: &str = "Reasoning";
/// Shown in place of a reply that has not produced any text yet.
const WAITING_FOR_REPLY: &str = "...";
/// Fractional scroll offsets and sub-pixel layout leave the viewport a hair short of the end.
const BOTTOM_TOLERANCE_PX: f32 = 2.0;

/// One message of the open session's visible branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    /// The stored message, or `None` for one that is still being stored.
    pub node_id: Option<NodeId>,
    pub role: Role,
    /// The text as shown and copied: the stored text with the display rules applied and the
    /// character and persona names filled in, without the thinking that is shown apart.
    pub text: String,
    /// `text` as handed to the markdown renderer, with its single newlines kept as line breaks.
    markdown: String,
    /// The model's thinking, shown collapsed above the text.
    pub reasoning: Option<String>,
    /// The text as stored, which is what an edit starts from.
    pub stored_text: String,
    /// Zero-based position among the messages that share this one's parent.
    pub sibling_index: usize,
    /// How many messages share this one's parent, itself included.
    pub sibling_count: usize,
}

impl ChatMessage {
    fn pending(role: Role, text: String) -> Self {
        Self {
            node_id: None,
            role,
            stored_text: text.clone(),
            markdown: keep_line_breaks(&text).into_owned(),
            text,
            reasoning: None,
            sibling_index: 0,
            sibling_count: 1,
        }
    }

    /// The position among the siblings as "i/n" (counting from 1), when there are any.
    pub fn branch_label(&self) -> Option<String> {
        (self.sibling_count > 1)
            .then(|| format!("{}/{}", self.sibling_index + 1, self.sibling_count))
    }
}

/// The messages of the session's visible branch, first to last, as the chat shows them. `db` is
/// where the character and persona names that fill the messages' macros are read from, and
/// `display` says which rules and reasoning preset shape the shown text.
#[expect(
    clippy::expect_used,
    reason = "every id of the visible branch is a node of the tree it came from"
)]
pub fn visible_messages(
    session: &Session,
    db: Option<&Database>,
    display: &DisplaySettings,
) -> Vec<ChatMessage> {
    session
        .tree
        .current_branch_ids()
        .iter()
        .zip(shown_branch(session, db, display))
        .map(|(&id, shown)| {
            let node = session
                .tree
                .node(id)
                .expect("the visible branch holds only messages of the tree");
            let (sibling_index, sibling_count) = session.tree.sibling_info(id);
            ChatMessage {
                node_id: Some(id),
                role: node.message.role,
                markdown: keep_line_breaks(&shown.text).into_owned(),
                text: shown.text,
                reasoning: shown.reasoning,
                stored_text: node.message.content.clone(),
                sibling_index,
                sibling_count,
            }
        })
        .collect()
}

/// The open session as the chat pane shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownSession {
    pub id: String,
    pub name: String,
    pub message_count: usize,
    pub messages: Vec<ChatMessage>,
    /// The names that fill the macros of the reply streaming in, as they filled the messages.
    pub names: Option<RoleNames>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatViewEvent {
    /// A generation ended: the reply, the partial reply or only the user message is stored.
    Settled,
    /// A slash command was submitted from the composer. The owner runs it.
    Command(&'static CommandInfo),
    /// The user asked to move to the sibling of this message in the given direction.
    SwitchBranch {
        node_id: NodeId,
        direction: Direction,
    },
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

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::System => "System",
        Role::Summary => "Summary",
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
    /// A new message, to be answered.
    Send(String),
    /// Another try at the answer to the last stored message, which is the user's.
    Retry,
    /// Another reply to the user message that this reply answers.
    RetryReply(NodeId),
    /// A sibling of a message with new text. A user message is answered; a reply only stored.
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
        !matches!(
            self,
            Self::Edit {
                role: Role::Assistant,
                ..
            }
        )
    }

    /// What answers the same message again once this one failed.
    fn after_failure(&self) -> Self {
        match self {
            Self::RetryReply(node_id) => Self::RetryReply(*node_id),
            Self::Send(_) | Self::Retry | Self::Edit { .. } => Self::Retry,
        }
    }
}

/// What a request left running.
enum Started {
    Generating(Generation),
    Stored,
}

fn run_request(
    ctx: &ChatContext,
    session_id: &str,
    request: &Request,
    stop: StopHandle,
) -> Result<Started, ChatError> {
    Ok(match request {
        Request::Send(text) => Started::Generating(chat::send(ctx, session_id, text, stop)?),
        Request::Retry => Started::Generating(chat::retry(ctx, session_id, stop)?),
        Request::RetryReply(node_id) => {
            Started::Generating(branches::retry_reply(ctx, session_id, *node_id, stop)?)
        }
        Request::Edit { node_id, text, .. } => {
            match branches::edit_message(ctx, session_id, *node_id, text, stop)? {
                EditOutcome::Generating(generation) => Started::Generating(generation),
                EditOutcome::Stored { .. } => Started::Stored,
            }
        }
    })
}

/// A generation the view is following. Dropping it, whether the view moved to another session or
/// went away, stops the generation, even one whose request is still being stored.
struct ActiveGeneration {
    stop: StopHandle,
    request: Request,
    _events: Task<()>,
}

impl Drop for ActiveGeneration {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// A message whose text is being edited in place.
struct Editing {
    node_id: NodeId,
    role: Role,
    original: String,
    state: Entity<TextareaState>,
    _subscription: Subscription,
}

pub struct ChatView {
    display: Arc<DisplaySettings>,
    /// The parsed markdown of each message row, by position, kept in step with the messages as
    /// the view renders.
    bodies: Vec<Entity<TextViewState>>,
    /// The parsed markdown of the reply streaming in.
    draft_body: Entity<TextViewState>,
    /// The reply streaming in as it is shown, updated as the view renders.
    draft_shown: Option<ShownMessage>,
    /// The messages whose stored text is shown instead of the rendered message, each in a
    /// read-only field so it can be selected.
    raw: HashMap<NodeId, Entity<TextareaState>>,
    /// The messages whose reasoning is expanded. Reasoning starts collapsed.
    reasoning_open: HashSet<NodeId>,
    draft_reasoning_open: bool,
    shown: Option<ShownSession>,
    context: Option<ChatContext>,
    generation: Option<ActiveGeneration>,
    draft: Option<String>,
    reasoning: String,
    error: Option<SharedString>,
    /// Why nothing can be sent, while the settings the chat needs are not loaded.
    unavailable: Option<SharedString>,
    /// What answers again the message a failure left unanswered.
    retry: Option<Request>,
    /// A retry or edit asked for while a generation runs, started once that generation has ended.
    queued: Option<Request>,
    /// What a slash command wants to tell the user, shown under the messages until they type,
    /// send or switch session.
    note: Option<SharedString>,
    suggestions: Option<Suggestions>,
    /// Whose branch controls a slash command asked to focus: the message at this index.
    branch_target: Option<usize>,
    branch_focus: FocusHandle,
    editing: Option<Editing>,
    composer: Entity<TextareaState>,
    focus_handle: FocusHandle,
    message_focus: Vec<FocusHandle>,
    scroll: ScrollHandle,
    follow: AutoFollow,
    estimator: Option<TokenEstimator>,
    token_estimate: Option<usize>,
    estimate_task: Option<Task<()>>,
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
                .placeholder("Message")
        });
        let subscription = cx.subscribe_in(
            &composer,
            window,
            |view, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => view.submit_composer(window, cx),
                InputEvent::Change => view.draft_changed(cx),
                InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        let draft_body = cx.new(|cx| TextViewState::markdown("", cx));
        Self {
            display,
            bodies: Vec::new(),
            draft_body,
            draft_shown: None,
            raw: HashMap::new(),
            reasoning_open: HashSet::new(),
            draft_reasoning_open: false,
            shown: None,
            context: None,
            generation: None,
            draft: None,
            reasoning: String::new(),
            error: None,
            unavailable: None,
            retry: None,
            queued: None,
            note: None,
            suggestions: None,
            branch_target: None,
            branch_focus: cx.focus_handle(),
            editing: None,
            composer,
            focus_handle: cx.focus_handle(),
            message_focus: Vec::new(),
            scroll: ScrollHandle::new(),
            follow: AutoFollow::new(),
            estimator: None,
            token_estimate: None,
            estimate_task: None,
            _subscriptions: vec![subscription],
        }
    }

    pub fn shown(&self) -> Option<&ShownSession> {
        self.shown.as_ref()
    }

    /// The messages on screen, in order, not counting the reply still streaming.
    pub fn messages(&self) -> &[ChatMessage] {
        self.shown.as_ref().map_or(&[], |shown| &shown.messages)
    }

    /// The reply as received so far, while one is streaming.
    pub fn draft(&self) -> Option<&str> {
        self.draft.as_deref()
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

    pub fn token_estimate(&self) -> Option<usize> {
        self.token_estimate
    }

    /// What the last slash command told the user, as shown under the messages.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The commands suggested for what is typed, in the order shown. Empty when no list is open.
    pub fn suggested_commands(&self) -> Vec<&'static str> {
        self.suggestions
            .as_ref()
            .map_or_else(Vec::new, |s| s.items().iter().map(|c| c.name).collect())
    }

    /// The suggested command that Tab or Enter would take.
    pub fn selected_suggestion(&self) -> Option<&'static str> {
        self.suggestions.as_ref().map(|s| s.selected().name)
    }

    /// Whether the branch controls that a slash command pointed at have the keyboard focus.
    pub fn branch_controls_focused(&self, window: &Window) -> bool {
        self.branch_focus.is_focused(window)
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
            .map(|body| body.read(cx).rendered_text().as_str().to_owned())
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
            .is_some_and(|node_id| self.reasoning_open.contains(&node_id))
    }

    fn raw_state(&self, index: usize) -> Option<&Entity<TextareaState>> {
        self.messages()
            .get(index)
            .and_then(|message| message.node_id)
            .and_then(|node_id| self.raw.get(&node_id))
    }

    /// [`ChatView::rendered_text`] of the reply streaming in, while there is one.
    pub fn rendered_draft_text(&self, cx: &gpui::App) -> Option<String> {
        self.draft
            .is_some()
            .then(|| self.draft_body.read(cx).rendered_text().as_str().to_owned())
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
    pub fn connect(&mut self, context: Option<ChatContext>, cx: &mut Context<Self>) {
        self.context = context;
        self.unavailable = None;
        self.estimator = None;
        cx.notify();
    }

    /// Takes the connection away and shows `reason` under the messages until the next
    /// [`ChatView::connect`].
    pub fn disconnect(&mut self, reason: String, cx: &mut Context<Self>) {
        self.context = None;
        self.unavailable = Some(reason.into());
        self.estimator = None;
        cx.notify();
    }

    /// Shows the open session, or none. Showing a different session than before ends a
    /// generation in progress, which keeps what it had received.
    pub fn show(&mut self, shown: Option<ShownSession>, cx: &mut Context<Self>) {
        let same_session = self.shown.as_ref().map(|s| &s.id) == shown.as_ref().map(|s| &s.id);
        if !same_session {
            self.abandon_generation();
            self.error = None;
            self.retry = None;
            self.note = None;
            self.branch_target = None;
            self.message_focus.clear();
            self.editing = None;
            self.raw.clear();
            self.reasoning_open.clear();
            self.follow.resume();
        }
        self.shown = shown;
        let editing_is_shown = self.editing.as_ref().is_none_or(|editing| {
            self.messages()
                .iter()
                .any(|message| message.node_id == Some(editing.node_id))
        });
        if !editing_is_shown {
            self.editing = None;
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
        self.draft = None;
        self.reasoning.clear();
    }

    /// Shows `message` under the messages as the answer to a slash command.
    pub fn show_note(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(message.into());
        cx.notify();
    }

    /// Acts on what is in the composer: a command is handed to the owner, an unknown one is
    /// refused with its text kept for fixing, anything else is sent as a message.
    fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        match commands::parse_input(&text) {
            Input::Message(body) => self.send_message(body.to_owned(), window, cx),
            Input::Command { command, .. } => {
                self.clear_composer(window, cx);
                cx.emit(ChatViewEvent::Command(command));
            }
            Input::Unknown { name } => {
                self.suggestions = None;
                self.show_note(format!("Unknown command {name}"), cx);
            }
        }
    }

    fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.estimate_task = None;
        self.token_estimate = None;
        self.suggestions = None;
        self.note = None;
        cx.notify();
    }

    /// Sends `text`, which is stored as given, when a reply can be asked for.
    fn send_message(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation.is_some() || self.shown.is_none() || self.context.is_none() {
            return;
        }
        self.clear_composer(window, cx);
        if let Some(shown) = self.shown.as_mut() {
            shown
                .messages
                .push(ChatMessage::pending(Role::User, text.clone()));
        }
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        self.start(Request::Send(text), window, cx);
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
        if self.context.is_none() {
            self.show_note("The chat is not connected, so nothing can be retried.", cx);
            return;
        }
        self.begin(request, window, cx);
    }

    /// Puts the keyboard focus on the branch controls of the last message that has siblings (the
    /// /branch command), or says there are none.
    pub fn focus_branch_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation.is_some() {
            self.show_note("Branches can be browsed once the reply has finished.", cx);
            return;
        }
        let Some(index) = self
            .messages()
            .iter()
            .rposition(|message| message.sibling_count > 1)
        else {
            self.show_note("There are no branches here.", cx);
            return;
        };
        self.branch_target = Some(index);
        window.focus(&self.branch_focus, cx);
        cx.notify();
    }

    /// Asks again for the reply that failed, without sending its message twice.
    pub fn retry_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.retry.clone().filter(|_| self.generation.is_none()) else {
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
        } else {
            self.start(request, window, cx);
        }
    }

    /// Shows what the request will leave on screen before it is stored: the messages it replaces
    /// are gone, and a message that was edited is shown as typed.
    fn show_pending(&mut self, request: &Request) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        let cut_before = |messages: &mut Vec<ChatMessage>, node_id: NodeId| {
            if let Some(position) = messages
                .iter()
                .position(|message| message.node_id == Some(node_id))
            {
                messages.truncate(position);
            }
        };
        match request {
            Request::RetryReply(node_id) => cut_before(&mut shown.messages, *node_id),
            Request::Edit {
                node_id,
                role: Role::User,
                text,
                ..
            } => {
                cut_before(&mut shown.messages, *node_id);
                shown
                    .messages
                    .push(ChatMessage::pending(Role::User, text.clone()));
            }
            Request::Send(_) | Request::Retry | Request::Edit { .. } => {}
        }
    }

    fn start(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(context)) = (&self.shown, self.context.clone()) else {
            return;
        };
        let session_id = shown.id.clone();
        self.error = None;
        self.retry = None;
        self.note = None;
        self.draft = request.generates().then(String::new);
        self.reasoning.clear();
        self.draft_reasoning_open = false;
        self.follow.resume();
        if self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.composer_focus(cx), cx);
        }
        self.show_pending(&request);

        let stop = StopHandle::default();
        let sent = request.clone();
        let blocking_stop = stop.clone();
        let started = tokio_bridge::spawn_blocking(cx, move || {
            run_request(&context, &session_id, &sent, blocking_stop)
        });
        let refused = request.clone();
        let events = cx.spawn_in(window, async move |this, cx| {
            let started = match started.await {
                Ok(Ok(started)) => Ok(started),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let mut generation = match started {
                Ok(Started::Generating(generation)) => generation,
                Ok(Started::Stored) => {
                    this.update_in(cx, |view, window, cx| view.finish_generation(window, cx))
                        .ok();
                    return;
                }
                Err(message) => {
                    this.update_in(cx, |view, window, cx| {
                        view.request_refused(&refused, message, window, cx);
                    })
                    .ok();
                    return;
                }
            };
            while let Some(event) = generation.events.recv().await {
                let applied = this.update_in(cx, |view, window, cx| view.apply(event, window, cx));
                if applied.is_err() {
                    return;
                }
            }
            this.update_in(cx, |view, window, cx| view.ended_without_result(window, cx))
                .ok();
        });
        self.generation = Some(ActiveGeneration {
            stop,
            request,
            _events: events,
        });
        cx.notify();
    }

    /// Ends the generation in progress; the partial reply is kept as a branch.
    pub fn stop_generation(&mut self, cx: &mut Context<Self>) {
        let Some(generation) = self.generation.as_ref() else {
            return;
        };
        generation.stop.stop();
        cx.notify();
    }

    /// The request never reached storage, so there is no stored message to retry. A message that
    /// was not stored goes back to the composer, and an edit back to the editor, instead of being
    /// lost.
    fn request_refused(
        &mut self,
        request: &Request,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Request::Send(text) = request {
            if let Some(shown) = self.shown.as_mut() {
                shown.messages.pop();
            }
            if self.composer.read(cx).value().is_empty() {
                self.composer.update(cx, |composer, cx| {
                    composer.set_value(text.clone(), window, cx)
                });
                self.draft_changed(cx);
            }
        }
        if let Request::Edit {
            node_id,
            role,
            original,
            text,
        } = request
            && self.editing.is_none()
        {
            self.show_editor(*node_id, *role, original.clone(), text.clone(), window, cx);
        }
        self.error = Some(message.into());
        self.finish_generation(window, cx);
    }

    /// What answers again the message of the generation in progress, for when it fails.
    fn retry_of_current(&self) -> Option<Request> {
        self.generation
            .as_ref()
            .map(|generation| generation.request.after_failure())
    }

    fn apply(&mut self, event: ChatEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ChatEvent::Token(text) => {
                self.draft.get_or_insert_with(String::new).push_str(&text);
                cx.notify();
            }
            ChatEvent::ReasoningToken(text) => {
                self.reasoning.push_str(&text);
                cx.notify();
            }
            ChatEvent::Finished { .. } | ChatEvent::Stopped { .. } => {
                self.finish_generation(window, cx);
            }
            ChatEvent::Failed {
                url,
                status,
                body_excerpt,
            } => {
                self.error = Some(describe_failure(&url, status, &body_excerpt).into());
                self.retry = self.retry_of_current();
                self.finish_generation(window, cx);
            }
            ChatEvent::StorageFailed { message } => {
                self.error = Some(format!("The reply could not be saved: {message}").into());
                self.retry = self.retry_of_current();
                self.finish_generation(window, cx);
            }
        }
    }

    fn ended_without_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation.is_some() {
            self.error = Some("The reply ended without a result.".into());
            self.retry = self.retry_of_current();
            self.finish_generation(window, cx);
        }
    }

    fn finish_generation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = None;
        self.draft = None;
        self.reasoning.clear();
        cx.emit(ChatViewEvent::Settled);
        if let Some(request) = self.queued.take() {
            // Deferred so the owner has reloaded the stored session before the request changes
            // what is on screen.
            cx.defer_in(window, move |view, window, cx| {
                view.start(request, window, cx);
            });
        }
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
            cx.emit(ChatViewEvent::SwitchBranch { node_id, direction });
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
        if !self.reasoning_open.remove(&node_id) {
            self.reasoning_open.insert(node_id);
        }
        cx.notify();
    }

    fn copy_message(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(message) = self.messages().get(index) {
            cx.write_to_clipboard(ClipboardItem::new_string(message.text.clone()));
        }
    }

    fn open_editor(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.messages().get(index) else {
            return;
        };
        let Some(node_id) = message.node_id else {
            return;
        };
        let (role, original) = (message.role, message.stored_text.clone());
        self.show_editor(node_id, role, original.clone(), original, window, cx);
    }

    /// Opens the editor on message `node_id` holding `text`, with the caret after it. `original`
    /// is the stored text, which saving unchanged text is compared against.
    fn show_editor(
        &mut self,
        node_id: NodeId,
        role: Role,
        original: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, COMPOSER_MAX_ROWS)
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

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            window.focus(&self.composer.read(cx).focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Stores the edited text as a new branch. Text that is blank stays in the editor, and text
    /// that did not change closes it without storing anything.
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
        let text = self.composer.read(cx).value().to_string();
        self.note = None;
        self.suggestions = Suggestions::for_text(&text);
        if text.trim().is_empty() {
            self.estimate_task = None;
            self.token_estimate = None;
            cx.notify();
            return;
        }
        let Some(context) = self.context.clone() else {
            return;
        };
        let known = self.estimator.clone();
        self.estimate_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ESTIMATE_DEBOUNCE).await;
            let counted = this.update(cx, |_, cx| {
                tokio_bridge::spawn(cx, async move {
                    let estimator = match known {
                        Some(estimator) => estimator,
                        None => TokenEstimator::new(context.client).await,
                    };
                    let tokens = estimator.estimate(&text).await;
                    (estimator, tokens)
                })
            });
            let Ok(counted) = counted else {
                return;
            };
            match counted.await {
                Ok((estimator, tokens)) => {
                    this.update(cx, |view, cx| {
                        view.estimator = Some(estimator);
                        view.token_estimate = Some(tokens);
                        cx.notify();
                    })
                    .ok();
                }
                Err(error) => tracing::error!(error = %error, "chat_view.token_estimate"),
            }
        }));
    }

    /// Moves the selected suggestion; keeps the key for the composer when none are shown.
    fn move_suggestion(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(suggestions) = self.suggestions.as_mut() {
            suggestions.move_selection(delta);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Takes the selected suggestion into the composer unless the text already names it. Returns
    /// what was done, or `None` when no suggestions are shown.
    fn accept_suggestion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Acceptance> {
        let text = self.composer.read(cx).value().to_string();
        let acceptance = self.suggestions.as_ref()?.accept(&text);
        if let Acceptance::Fill(name) = acceptance {
            self.composer.update(cx, |composer, cx| {
                composer.set_value(name, window, cx);
                composer.set_cursor_position(Position::new(0, u32::MAX), window, cx);
            });
            self.suggestions = Suggestions::for_text(name);
            cx.notify();
        }
        Some(acceptance)
    }

    /// Enter completes a partial name, and otherwise goes on to submit the composer.
    fn enter_in_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Acceptance::Fill(_)) = self.accept_suggestion(window, cx) {
            cx.stop_propagation();
        }
    }

    fn tab_in_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.accept_suggestion(window, cx).is_some() {
            cx.stop_propagation();
        }
    }

    fn close_suggestions(&mut self, cx: &mut Context<Self>) {
        if self.suggestions.take().is_some() {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn suggestion_list(&self, cx: &mut Context<Self>) -> Option<Div> {
        let suggestions = self.suggestions.as_ref()?;
        let rows = suggestions
            .items()
            .iter()
            .enumerate()
            .map(|(index, command)| {
                let name = command.name;
                let aliases = command.aliases.join(" ");
                let selected = index == suggestions.selected_index();
                h_flex()
                    .id(("chat-command-suggestion", index))
                    .debug_selector(|| suggestion_selector(name))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .when(selected, |row| row.bg(cx.theme().accent))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if let Some(suggestions) = view.suggestions.as_mut() {
                            suggestions.select(index);
                        }
                        window.focus(&view.composer.read(cx).focus_handle(cx), cx);
                        if let Some(Acceptance::Run) = view.accept_suggestion(window, cx) {
                            view.submit_composer(window, cx);
                        }
                    }))
                    .child(div().font_semibold().child(name))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(aliases),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(command.description),
                    )
            })
            .collect::<Vec<_>>();
        Some(
            v_flex()
                .debug_selector(|| SUGGESTIONS_SELECTOR.to_owned())
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .children(rows),
        )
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
        if self.message_focus.is_empty() {
            return;
        }
        let current = self
            .message_focus
            .iter()
            .position(|focus| focus.contains_focused(window, cx));
        let Some(index) = cursor_index(current, self.message_focus.len(), direction) else {
            return;
        };
        window.focus(&self.message_focus[index], cx);
        self.follow.following = false;
        self.scroll.scroll_to_item(index);
        cx.notify();
    }

    fn message_label(&self, role: Role) -> String {
        let author = self
            .shown
            .as_ref()
            .and_then(|shown| shown.names.as_ref())
            .map(|names| match role {
                Role::User => names.fill("{{user}}"),
                Role::Assistant => names.fill("{{char}}"),
                Role::System | Role::Summary => role_label(role).to_owned(),
            })
            .unwrap_or_else(|| role_label(role).to_owned());
        format!("{} message by {author}", role_label(role))
    }

    fn stored_row(
        &self,
        index: usize,
        message: &ChatMessage,
        body_state: &Entity<TextViewState>,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let idle = self.generation.is_none();
        let connected = self.context.is_some();
        let stored = message.node_id.is_some();
        let raw_shown = self.raw_state(index).is_some();
        let reasoning_open = self.is_reasoning_open(index);
        let editing_here = self
            .editing
            .as_ref()
            .filter(|editing| message.node_id == Some(editing.node_id));
        let body = match editing_here {
            Some(editing) => v_flex()
                .gap_1()
                .child(
                    div()
                        .debug_selector(|| EDITOR_SELECTOR.to_owned())
                        .child(Textarea::new(&editing.state).aria_label("Edit message")),
                )
                .child(
                    div()
                        .debug_selector(|| EDIT_SAVE_SELECTOR.to_owned())
                        .child(
                            Button::new(("chat-edit-save", index))
                                .label("Save")
                                .xsmall()
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.commit_edit(window, cx);
                                })),
                        ),
                )
                .into_any_element(),
            None => match self.raw_state(index) {
                Some(raw) => div()
                    .debug_selector(|| raw_selector(index))
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        Textarea::new(raw)
                            .aria_label("Stored message text")
                            .readonly(true),
                    )
                    .into_any_element(),
                None => div()
                    .debug_selector(|| body_selector(index))
                    .child(
                        TextView::new(body_state)
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .when(
                                body_state.read(cx).focus_handle().is_focused(window),
                                |text| text.border_color(cx.theme().ring),
                            )
                            .on_link_click(open_link),
                    )
                    .into_any_element(),
            },
        };
        let focus_next =
            self.branch_target == Some(index) && message.sibling_index + 1 < message.sibling_count;
        let focus_previous = self.branch_target == Some(index) && !focus_next;
        let branch = message.branch_label().map(|label| {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div().debug_selector(|| previous_selector(index)).child(
                        Button::new(("chat-previous", index))
                            .label("<")
                            .ghost()
                            .xsmall()
                            .when(focus_previous, |button| {
                                button.track_focus(&self.branch_focus)
                            })
                            .accessibility_label("Previous branch")
                            .tooltip("Previous branch")
                            .disabled(!idle || message.sibling_index == 0)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.switch_branch(index, Direction::Previous, cx);
                            })),
                    ),
                )
                .child(
                    div()
                        .debug_selector(|| branch_indicator_selector(index))
                        .text_xs()
                        .child(label),
                )
                .child(
                    div().debug_selector(|| next_selector(index)).child(
                        Button::new(("chat-next", index))
                            .label(">")
                            .ghost()
                            .xsmall()
                            .when(focus_next, |button| button.track_focus(&self.branch_focus))
                            .accessibility_label("Next branch")
                            .tooltip("Next branch")
                            .disabled(!idle || message.sibling_index + 1 >= message.sibling_count)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.switch_branch(index, Direction::Next, cx);
                            })),
                    ),
                )
        });
        let actions = h_flex()
            .gap_1()
            .when(message.role == Role::Assistant, |actions| {
                actions.child(
                    div().debug_selector(|| retry_row_selector(index)).child(
                        Button::new(("chat-row-retry", index))
                            .label("Retry")
                            .ghost()
                            .xsmall()
                            .disabled(!connected)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.retry_message(index, window, cx);
                            })),
                    ),
                )
            })
            .child(
                div().debug_selector(|| edit_selector(index)).child(
                    Button::new(("chat-row-edit", index))
                        .label("Edit")
                        .ghost()
                        .xsmall()
                        .disabled(!connected)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.open_editor(index, window, cx);
                        })),
                ),
            )
            .child(
                div().debug_selector(|| raw_toggle_selector(index)).child(
                    Button::new(("chat-row-raw", index))
                        .label("Raw")
                        .ghost()
                        .xsmall()
                        .selected(raw_shown)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.toggle_raw(index, window, cx);
                        })),
                ),
            )
            .child(
                div().debug_selector(|| copy_selector(index)).child(
                    Button::new(("chat-row-copy", index))
                        .label("Copy")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |view, _, _, cx| view.copy_message(index, cx))),
                ),
            );
        v_flex()
            .id(("chat-message", index))
            .flex_shrink_0()
            .role(gpui::Role::Article)
            .aria_label(self.message_label(message.role))
            .aria_value(message.text.clone())
            .track_focus(&self.message_focus[index])
            .border_2()
            .border_color(gpui::transparent_black())
            .focus(|style| style.border_color(cx.theme().ring))
            .rounded(cx.theme().radius)
            .p_1()
            .debug_selector(|| message_selector(index))
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(role_label(message.role)),
                    )
                    .when_some(branch, |header, branch| header.child(branch))
                    .child(div().flex_1())
                    .when(stored, |header| header.child(actions)),
            )
            .when_some(message.reasoning.clone(), |row, reasoning| {
                row.child(Self::reasoning_section(
                    ("chat-reasoning", index),
                    reasoning,
                    reasoning_open,
                    (
                        reasoning_toggle_selector(index),
                        reasoning_body_selector(index),
                    ),
                    move |view, _, cx| view.toggle_reasoning(index, cx),
                    cx,
                ))
            })
            .child(body)
    }

    /// Makes the parsed markdown of every row, and of the reply streaming in, follow the text now
    /// on screen. A row whose text only grew is appended to rather than parsed again.
    fn sync_markdown(&mut self, cx: &mut Context<Self>) {
        let Self {
            shown,
            bodies,
            draft,
            draft_body,
            draft_shown,
            reasoning,
            display,
            ..
        } = self;
        let messages = shown.as_ref().map_or(&[][..], |shown| &shown.messages);
        bodies.truncate(messages.len());
        while bodies.len() < messages.len() {
            bodies.push(cx.new(|cx| TextViewState::markdown("", cx)));
        }
        for (body, message) in bodies.iter().zip(messages) {
            body.update(cx, |body, cx| body.set_text(&message.markdown, cx));
        }
        *draft_shown = draft.as_ref().map(|draft| {
            let names = shown.as_ref().and_then(|shown| shown.names.as_ref());
            display.shown_draft(names, reasoning, draft)
        });
        if let Some(draft) = draft_shown {
            let text = if draft.text.is_empty() {
                WAITING_FOR_REPLY
            } else {
                &draft.text
            };
            let markdown = keep_line_breaks(text);
            draft_body.update(cx, |body, cx| body.set_text(&markdown, cx));
        }
    }

    /// The collapsed "Reasoning" section that shows `text` while `open`. `toggle` runs when the
    /// label is clicked.
    fn reasoning_section(
        id: impl Into<ElementId>,
        text: String,
        open: bool,
        selectors: (String, String),
        toggle: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Collapsible {
        let (toggle_selector, body_selector) = selectors;
        Collapsible::new()
            .open(open)
            .child(
                div().debug_selector(|| toggle_selector).child(
                    Button::new(id)
                        .label(REASONING_LABEL)
                        .ghost()
                        .xsmall()
                        .selected(open)
                        .on_click(cx.listener(move |view, _, window, cx| toggle(view, window, cx))),
                ),
            )
            .content(
                div()
                    .debug_selector(|| body_selector)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
    }

    fn message_row(
        &self,
        selector: String,
        role: Role,
        body: &Entity<TextViewState>,
        reasoning: Option<Collapsible>,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        v_flex()
            .id("streaming-message")
            .flex_shrink_0()
            .role(gpui::Role::Article)
            .aria_label(self.message_label(role))
            .aria_value(
                self.draft_shown
                    .as_ref()
                    .map_or_else(String::new, |draft| draft.text.clone()),
            )
            .debug_selector(|| selector)
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(role_label(role)),
            )
            .when_some(reasoning, |row, reasoning| row.child(reasoning))
            .child(
                div()
                    .debug_selector(|| DRAFT_BODY_SELECTOR.to_owned())
                    .child(
                        TextView::new(body)
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .when(body.read(cx).focus_handle().is_focused(window), |text| {
                                text.border_color(cx.theme().ring)
                            })
                            .on_link_click(open_link),
                    ),
            )
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.follow.following() {
            self.scroll.scroll_to_bottom();
        }
        self.sync_markdown(cx);
        let count = self.messages().len();
        self.message_focus.truncate(count);
        while self.message_focus.len() < count {
            self.message_focus.push(cx.focus_handle());
        }
        let generating = self.generation.is_some();
        let rows: Vec<_> = self
            .messages()
            .iter()
            .zip(&self.bodies)
            .enumerate()
            .map(|(index, (message, body))| self.stored_row(index, message, body, window, cx))
            .collect();
        let list = v_flex()
            .id("chat-message-list")
            .role(gpui::Role::Log)
            .aria_label("Messages")
            .track_focus(&self.focus_handle)
            .key_context("ChatMessages")
            .tab_stop(true)
            .border_2()
            .border_color(gpui::transparent_black())
            .focus(|style| style.border_color(cx.theme().ring))
            .rounded(cx.theme().radius)
            .gap_3()
            .p_1()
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
            .children(rows)
            .when(self.draft.is_some(), |list| {
                let reasoning = self
                    .draft_shown
                    .as_ref()
                    .and_then(|draft| draft.reasoning.clone());
                let reasoning = reasoning.map(|reasoning| {
                    Self::reasoning_section(
                        "chat-draft-reasoning",
                        reasoning,
                        self.draft_reasoning_open,
                        (
                            DRAFT_REASONING_TOGGLE_SELECTOR.to_owned(),
                            DRAFT_REASONING_BODY_SELECTOR.to_owned(),
                        ),
                        |view, _, cx| {
                            view.draft_reasoning_open = !view.draft_reasoning_open;
                            cx.notify();
                        },
                        cx,
                    )
                });
                list.child(self.message_row(
                    DRAFT_SELECTOR.to_owned(),
                    Role::Assistant,
                    &self.draft_body,
                    reasoning,
                    window,
                    cx,
                ))
            })
            .when_some(self.error.clone(), |list, message| {
                list.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .debug_selector(|| CHAT_ERROR_SELECTOR.to_owned())
                                .text_color(cx.theme().danger)
                                .child(message),
                        )
                        .when(self.retry.is_some(), |error| {
                            error.child(
                                div().debug_selector(|| RETRY_SELECTOR.to_owned()).child(
                                    Button::new("chat-retry")
                                        .label("Retry")
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.retry_failed(window, cx);
                                        })),
                                ),
                            )
                        }),
                )
            });

        let unavailable = self.unavailable.clone();
        let suggestion_list = self.suggestion_list(cx);
        let action = if generating {
            div().debug_selector(|| STOP_SELECTOR.to_owned()).child(
                Button::new("chat-stop")
                    .label("Stop")
                    .on_click(cx.listener(|view, _, _, cx| view.stop_generation(cx))),
            )
        } else {
            div().debug_selector(|| SEND_SELECTOR.to_owned()).child(
                Button::new("chat-send")
                    .label("Send")
                    .disabled(self.unavailable.is_some())
                    .on_click(cx.listener(|view, _, window, cx| view.submit_composer(window, cx))),
            )
        };
        let estimate = self
            .token_estimate
            .map_or_else(String::new, |tokens| format!("{tokens} tokens"));

        pane(CHAT_HEADING, CHAT_SELECTOR)
            .on_action(cx.listener(|view, _: &Escape, window, cx| {
                if view.editing.is_some() {
                    view.cancel_edit(window, cx);
                } else if view.generation.is_some() {
                    view.stop_generation(cx);
                } else {
                    cx.propagate();
                }
            }))
            .gap_2()
            .when_some(self.shown.as_ref(), |pane, shown| {
                pane.child(div().font_medium().child(shown.name.clone()))
            })
            .child(list)
            .when_some(self.note.clone(), |pane, note| {
                pane.child(
                    div()
                        .debug_selector(|| COMMAND_NOTE_SELECTOR.to_owned())
                        .text_color(cx.theme().warning)
                        .child(note),
                )
            })
            .when_some(unavailable, |pane, reason| {
                pane.child(
                    div()
                        .debug_selector(|| UNAVAILABLE_SELECTOR.to_owned())
                        .text_color(cx.theme().danger)
                        .child(reason),
                )
            })
            .child(
                v_flex()
                    .gap_1()
                    .children(suggestion_list)
                    .child(
                        div()
                            .debug_selector(|| TOKEN_ESTIMATE_SELECTOR.to_owned())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(estimate),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_end()
                            .child(
                                div()
                                    .debug_selector(|| COMPOSER_SELECTOR.to_owned())
                                    .flex_1()
                                    .capture_action(cx.listener(|view, _: &MoveUp, _, cx| {
                                        view.move_suggestion(-1, cx);
                                    }))
                                    .capture_action(cx.listener(|view, _: &MoveDown, _, cx| {
                                        view.move_suggestion(1, cx);
                                    }))
                                    .capture_action(cx.listener(
                                        |view, action: &Enter, window, cx| {
                                            if !action.shift && !action.secondary {
                                                view.enter_in_suggestions(window, cx);
                                            }
                                        },
                                    ))
                                    .capture_action(cx.listener(
                                        |view, _: &IndentInline, window, cx| {
                                            view.tab_in_suggestions(window, cx);
                                        },
                                    ))
                                    .capture_action(cx.listener(|view, _: &Escape, _, cx| {
                                        view.close_suggestions(cx);
                                    }))
                                    .child(Textarea::new(&self.composer).aria_label("Message")),
                            )
                            .child(action),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
