//! The chat pane: the open session's messages, the reply as it streams in, the composer and the
//! input token estimate.
//!
//! The view owns what it shows and talks to the application crate's chat operations itself. It
//! reports [`ChatViewEvent::Settled`] when a generation has ended so the owner can reload the
//! stored session and hand it back through [`ChatView::show`].

use std::time::Duration;

use adamantine_app::chat::{self, ChatContext, ChatEvent, StopHandle};
use adamantine_app::token_estimate::TokenEstimator;
use adamantine_core::session::{Message, Role};
use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement, Render, ScrollEvent, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::button::Button;
use gpui_component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};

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

/// Names a message row's root element so headless tests can find where it was laid out.
pub fn message_selector(index: usize) -> String {
    format!("chat-message-{index}")
}

/// Typing pauses this long before the token estimate is requested, so a burst of keystrokes costs
/// one tokenize request.
const ESTIMATE_DEBOUNCE: Duration = Duration::from_millis(300);
const COMPOSER_MAX_ROWS: usize = 8;
/// Fractional scroll offsets and sub-pixel layout leave the viewport a hair short of the end.
const BOTTOM_TOLERANCE_PX: f32 = 2.0;

/// One message of the open session's visible branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub text: String,
}

impl From<&Message> for ChatMessage {
    fn from(message: &Message) -> Self {
        Self {
            role: message.role,
            text: message.content.clone(),
        }
    }
}

/// The open session as the chat pane shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownSession {
    pub id: String,
    pub name: String,
    pub message_count: usize,
    pub messages: Vec<ChatMessage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatViewEvent {
    /// A generation ended: the reply, the partial reply or only the user message is stored.
    Settled,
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

/// What starts a generation: a new message, or another try at the last stored one.
#[derive(Clone)]
enum Request {
    Send(String),
    Retry,
}

/// A generation the view is following. Dropping it, whether the view moved to another session or
/// went away, stops the generation, even one whose request is still being stored.
struct ActiveGeneration {
    stop: StopHandle,
    _events: Task<()>,
}

impl Drop for ActiveGeneration {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

pub struct ChatView {
    shown: Option<ShownSession>,
    context: Option<ChatContext>,
    generation: Option<ActiveGeneration>,
    draft: Option<String>,
    reasoning: String,
    error: Option<SharedString>,
    /// Why nothing can be sent, while the settings the chat needs are not loaded.
    unavailable: Option<SharedString>,
    /// Whether the failure left a stored message that a retry can answer.
    can_retry: bool,
    composer: Entity<TextareaState>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    follow: AutoFollow,
    estimator: Option<TokenEstimator>,
    token_estimate: Option<usize>,
    estimate_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatViewEvent> for ChatView {}

impl ChatView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
                InputEvent::PressEnter { shift: false, .. } => view.send_draft(window, cx),
                InputEvent::Change => view.draft_changed(cx),
                InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        Self {
            shown: None,
            context: None,
            generation: None,
            draft: None,
            reasoning: String::new(),
            error: None,
            unavailable: None,
            can_retry: false,
            composer,
            focus_handle: cx.focus_handle(),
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

    /// The model's thinking received so far in the current reply. Not shown until reasoning is
    /// rendered.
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
        self.can_retry
    }

    pub fn token_estimate(&self) -> Option<usize> {
        self.token_estimate
    }

    pub fn composer_text(&self, cx: &gpui::App) -> String {
        self.composer.read(cx).value().to_string()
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
            self.can_retry = false;
            self.follow.resume();
        }
        self.shown = shown;
        cx.notify();
    }

    fn abandon_generation(&mut self) {
        self.generation = None;
        self.draft = None;
        self.reasoning.clear();
    }

    fn send_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation.is_some() || self.shown.is_none() || self.context.is_none() {
            return;
        }
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.estimate_task = None;
        self.token_estimate = None;
        if let Some(shown) = self.shown.as_mut() {
            shown.messages.push(ChatMessage {
                role: Role::User,
                text: text.clone(),
            });
        }
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        self.start(Request::Send(text), window, cx);
    }

    /// Asks again for the reply to the last message after a failure, without sending it twice.
    pub fn retry_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generation.is_some() || !self.can_retry {
            return;
        }
        self.start(Request::Retry, window, cx);
    }

    fn start(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(context)) = (&self.shown, self.context.clone()) else {
            return;
        };
        let session_id = shown.id.clone();
        self.error = None;
        self.can_retry = false;
        self.draft = Some(String::new());
        self.reasoning.clear();
        self.follow.resume();

        let stop = StopHandle::default();
        let sent = request.clone();
        let blocking_stop = stop.clone();
        let started = tokio_bridge::spawn_blocking(cx, move || match &sent {
            Request::Send(text) => chat::send(&context, &session_id, text, blocking_stop),
            Request::Retry => chat::retry(&context, &session_id, blocking_stop),
        });
        let events = cx.spawn_in(window, async move |this, cx| {
            let started = match started.await {
                Ok(Ok(generation)) => Ok(generation),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let mut generation = match started {
                Ok(generation) => generation,
                Err(message) => {
                    this.update_in(cx, |view, window, cx| {
                        view.request_refused(&request, message, window, cx);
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
        self.generation = Some(ActiveGeneration {
            stop,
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
    /// was not stored goes back to the composer instead of being lost.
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
        self.error = Some(message.into());
        self.finish_generation(cx);
    }

    fn apply(&mut self, event: ChatEvent, cx: &mut Context<Self>) {
        match event {
            ChatEvent::Token(text) => {
                self.draft.get_or_insert_with(String::new).push_str(&text);
                cx.notify();
            }
            ChatEvent::ReasoningToken(text) => self.reasoning.push_str(&text),
            ChatEvent::Finished { .. } | ChatEvent::Stopped { .. } => self.finish_generation(cx),
            ChatEvent::Failed {
                url,
                status,
                body_excerpt,
            } => {
                self.error = Some(describe_failure(&url, status, &body_excerpt).into());
                self.can_retry = true;
                self.finish_generation(cx);
            }
            ChatEvent::StorageFailed { message } => {
                self.error = Some(format!("The reply could not be saved: {message}").into());
                self.can_retry = true;
                self.finish_generation(cx);
            }
        }
    }

    fn ended_without_result(&mut self, cx: &mut Context<Self>) {
        if self.generation.is_some() {
            self.error = Some("The reply ended without a result.".into());
            self.can_retry = true;
            self.finish_generation(cx);
        }
    }

    fn finish_generation(&mut self, cx: &mut Context<Self>) {
        self.generation = None;
        self.draft = None;
        self.reasoning.clear();
        cx.emit(ChatViewEvent::Settled);
        cx.notify();
    }

    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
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

    /// Re-reads where the list is after the user scrolled it.
    fn sync_follow(&mut self) {
        self.follow.scrolled_to(
            self.scroll.offset().y.as_f32(),
            self.scroll.max_offset().y.as_f32(),
        );
    }

    fn message_row(&self, selector: String, role: Role, text: String, cx: &Context<Self>) -> Div {
        v_flex()
            .debug_selector(|| selector)
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(role_label(role)),
            )
            .child(div().child(text))
    }
}

impl Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.follow.following() {
            self.scroll.scroll_to_bottom();
        }
        let generating = self.generation.is_some();
        let rows: Vec<Div> = self
            .messages()
            .iter()
            .enumerate()
            .map(|(index, message)| {
                self.message_row(
                    message_selector(index),
                    message.role,
                    message.text.clone(),
                    cx,
                )
            })
            .collect();
        let list = div()
            .id("chat-message-list")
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
            .child(
                v_flex()
                    .gap_3()
                    .children(rows)
                    .when_some(self.draft.clone(), |list, draft| {
                        let text = if draft.is_empty() {
                            "...".to_owned()
                        } else {
                            draft
                        };
                        list.child(self.message_row(
                            DRAFT_SELECTOR.to_owned(),
                            Role::Assistant,
                            text,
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
                                .when(self.can_retry, |error| {
                                    error.child(
                                        div().debug_selector(|| RETRY_SELECTOR.to_owned()).child(
                                            Button::new("chat-retry").label("Retry").on_click(
                                                cx.listener(|view, _, window, cx| {
                                                    view.retry_reply(window, cx);
                                                }),
                                            ),
                                        ),
                                    )
                                }),
                        )
                    }),
            );

        let unavailable = self.unavailable.clone();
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
                    .on_click(cx.listener(|view, _, window, cx| view.send_draft(window, cx))),
            )
        };
        let estimate = self
            .token_estimate
            .map_or_else(String::new, |tokens| format!("{tokens} tokens"));

        pane(CHAT_HEADING, CHAT_SELECTOR)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|view, _: &Escape, _, cx| {
                if view.generation.is_some() {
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
                                    .child(Textarea::new(&self.composer)),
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
