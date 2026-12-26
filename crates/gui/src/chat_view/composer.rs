//! The composer: the card that holds the text and the chips, the line over it while a reply
//! generates, and the context strip under it.

use adamantine_app::condensing::CONDENSING_STATUS;
use adamantine_core::session::Role;
use adamantine_core::text::error_chain;
use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, Div, DragMoveEvent, ExternalPaths,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Stateful,
    StatefulInteractiveElement as _, Styled, Window, container_query, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Textarea};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::attach::docked_files_height;
use super::dock::{BANNER_GAP, CHOOSE_CHARACTER_LABEL, floating_layer, note_element, note_room};
use super::steering::who_speaks_least_height;
use super::{
    Answerer, Asked, CHAT_ERROR_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR,
    CONTEXT_STRIP_SELECTOR, ChatView, ChatViewEvent, DOCKED_ROWS, FAILURE_SETTINGS_SELECTOR,
    NO_SESSION, NO_SESSION_SELECTOR, PLACEHOLDER_SELECTOR, REPLYING_STATUS_SELECTOR,
    RETRY_SELECTOR, SAVE_UNSAVED_SELECTOR, SEND_HINT_SELECTOR, SEND_SELECTOR,
    START_CHARACTER_SELECTOR, STOP_SELECTOR, Thought, TurnState, UNANSWERED_SELECTOR,
    WRITING_ACTIVITY_SELECTOR, WRITING_STATUS_SELECTOR, duration_label,
};
use crate::composer_chips::LABELLED_ROW_MIN_WIDTH;
use crate::feedback_line::{Tone, summed_up_line};
use crate::startup::MIN_WINDOW_HEIGHT;
use crate::theme::type_scale::{CONTEXT_STRIP_SIZE, HEADING_SIZE, SECONDARY_SIZE};

/// What the line over the composer says of a last message that no reply follows.
const NO_REPLY_YET: &str = "No reply yet";
const CARD_BORDER: Pixels = px(1.);
const CARD_RADIUS: Pixels = px(16.);
const CARD_SHADOW_OFFSET_Y: Pixels = px(1.);
/// GPUI takes a shadow's blur as the Gaussian's deviation, half of the design's 3 px radius.
const CARD_SHADOW_BLUR: Pixels = px(1.5);
const CARD_SHADOW_ALPHA: f32 = 0.06;
const BODY_PADDING_TOP: Pixels = px(12.);
const BODY_PADDING_BOTTOM: Pixels = px(6.);
const BODY_PADDING_X: Pixels = px(16.);
/// The text field's size, whose own padding the body's padding makes up to the design's.
const FIELD_SIZE: Size = Size::Small;
const TYPED_LINE_HEIGHT: Pixels = px(21.);
/// How many lines high the text of the start screen's card is in the smallest window, which has
/// room for no more.
const START_MIN_ROWS: usize = 3;
/// The same in a window with room to spare.
const START_MAX_ROWS: usize = 5;
/// How many of those lines the files of a draft take.
const START_FILE_ROWS: usize = 2;
/// Names the room of the card that holds the files of the draft.
const FILES_SELECTOR: &str = "composer-files";
/// Names the line under the composer while it is the reason Enter did nothing.
const REFUSED_HINT_ID: &str = "chat-refused-hint";
const FOOTER_MIN_HEIGHT: Pixels = px(40.);
const FOOTER_PADDING: Pixels = px(8.);
const FOOTER_GAP: Pixels = px(4.);
const ACTION_SIZE: Pixels = px(32.);
const ACTION_RADIUS: Pixels = px(16.);
const ACTION_ICON_SIZE: Pixels = px(16.);
const STOP_SQUARE_SIZE: Pixels = px(8.);
const STOP_SQUARE_RADIUS: Pixels = px(1.);
/// The message list keeps this much empty at its end for the line over the composer.
pub(super) const STATUS_HEIGHT: Pixels = px(24.);
const STATUS_PADDING_X: Pixels = px(6.);
const STATUS_PADDING_BOTTOM: Pixels = px(8.);
const STATUS_GAP: Pixels = px(6.);
const STATUS_LINE_HEIGHT: Pixels = px(16.);
/// Two lines of words. What this is over [`STATUS_HEIGHT`] is less than a row keeps empty under
/// its text.
const FAILURE_HEIGHT: Pixels = px(36.);
const FAILURE_PADDING_BOTTOM: Pixels = px(5.);
const STRIP_PADDING_X: Pixels = px(8.);
const STRIP_GAP: Pixels = px(8.);
const STRIP_LINE_HEIGHT: Pixels = px(15.);
/// Holds a count of seven digits against a limit of seven.
const COUNT_WIDTH: Pixels = px(170.);
/// Holds the longest hint that no name is in.
const HINT_WIDTH: Pixels = px(270.);
/// The space between the card, the strip under it and the suggestions over it.
const COMPOSER_GAP: Pixels = px(6.);

const FAILURE_REPORT_TITLE: &str = "What went wrong";
const OPEN_SETTINGS: &str = "Open Settings";
/// Stands in the context strip for a count not known yet.
const UNCOUNTED: &str = "\u{2026}";
/// What the empty composer of a group says, where `@` chooses who replies.
const GROUP_PLACEHOLDER: &str = "Message, or @ to choose who replies";

/// The height of the start screen's card, whatever it holds.
pub(super) fn start_card_height(window: &Window) -> Pixels {
    BODY_PADDING_TOP
        + start_rows(window) * TYPED_LINE_HEIGHT
        + BODY_PADDING_BOTTOM
        + FOOTER_MIN_HEIGHT
        + CARD_BORDER * 2.
}

/// How many lines high the text of the start screen's card is. Half of any window height over the
/// minimum is below the centre, and a line is added for each that fits there.
fn start_rows(window: &Window) -> usize {
    let extra = (window.viewport_size().height - px(MIN_WINDOW_HEIGHT)).max(px(0.)) / 2.;
    let additional = (extra / TYPED_LINE_HEIGHT).floor() as usize;
    (START_MIN_ROWS + additional).min(START_MAX_ROWS)
}

/// A line over the composer that offers something: `text`, which takes the room, and `buttons`,
/// each named by its selector.
fn line_with_buttons(
    text: impl IntoElement,
    buttons: impl IntoIterator<Item = (&'static str, Button)>,
) -> Div {
    h_flex()
        .h(FAILURE_HEIGHT)
        .px(STATUS_PADDING_X)
        .pb(FAILURE_PADDING_BOTTOM)
        .gap(STATUS_GAP)
        .child(text)
        .children(buttons.into_iter().map(|(selector, button)| {
            div()
                .flex_shrink_0()
                .debug_selector(|| selector.to_owned())
                .child(button)
        }))
}

fn headline() -> Div {
    div().text_center().pb(BODY_PADDING_TOP).child(
        div()
            .id(NO_SESSION_SELECTOR)
            .debug_selector(|| NO_SESSION_SELECTOR.to_owned())
            .role(gpui::Role::Heading)
            .aria_label(NO_SESSION)
            .text_size(HEADING_SIZE)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(NO_SESSION),
    )
}

fn choose_character(cx: &Context<ChatView>) -> Div {
    h_flex().justify_center().child(
        Button::new(START_CHARACTER_SELECTOR)
            .debug_selector(|| START_CHARACTER_SELECTOR.to_owned())
            .ghost()
            .label(CHOOSE_CHARACTER_LABEL)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatViewEvent::ChooseCharacter))),
    )
}

/// `number` with a comma before every group of three digits but the first.
pub(super) fn thousands_separated(number: usize) -> String {
    let digits = number.to_string();
    digits
        .chars()
        .enumerate()
        .flat_map(|(index, digit)| {
            let starts_group = index > 0 && (digits.len() - index).is_multiple_of(3);
            starts_group.then_some(',').into_iter().chain([digit])
        })
        .collect()
}

/// The token count the context strip shows: `tokens`, or an ellipsis while they are not
/// counted, and `limit` after a slash when there is one. Both numbers have their thousands
/// separated by commas.
fn context_strip_label(tokens: Option<usize>, limit: Option<usize>) -> String {
    let tokens = tokens.map_or_else(|| UNCOUNTED.to_owned(), thousands_separated);
    match limit {
        Some(limit) => format!("{tokens} / {} tokens", thousands_separated(limit)),
        None => format!("{tokens} tokens"),
    }
}

impl ChatView {
    /// The token count under the composer, as the context strip shows it: the next prompt's
    /// tokens, with the draft and its attached files in it, against
    /// [`NextPrompt::context_limit`], the limit that prompt is trimmed to, which a server's
    /// report can only lower from the configured size. A prompt not yet counted shows an ellipsis
    /// for its count and no limit. `None` while no session is open or there is no connection, as
    /// nothing is then being counted.
    ///
    /// [`NextPrompt::context_limit`]: adamantine_app::chat::NextPrompt::context_limit
    pub fn context_strip(&self) -> Option<String> {
        self.open.session.as_ref()?;
        self.connection.as_ref()?;
        Some(context_strip_label(
            self.open.prompt_tokens,
            self.open.context_limit,
        ))
    }

    /// The text of the line over the composer for as long as a request that asks for a reply
    /// runs. Between a group's replies, while its turn chain has no reply streaming, it says the
    /// next speaker is being chosen; a solo reply streams from the request's start.
    pub fn writing_status(&self, cx: &App) -> Option<String> {
        self.writer_and_activity(cx).map(|parts| parts.concat())
    }

    /// [`Self::writing_status`] as the writer's name, if it has one, and what follows it, which a
    /// narrow chat never cuts short.
    fn writer_and_activity(&self, cx: &App) -> Option<[String; 2]> {
        let running = self.open.turn.running()?;
        if self.open.summarizing {
            return Some([String::new(), CONDENSING_STATUS.to_owned()]);
        }
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(running.started_at);
        let waited = duration_label(elapsed.as_secs());
        if running.draft.is_none() && self.answerer() == Answerer::Cast {
            let choosing = format!("Choosing who speaks\u{2026} {waited}");
            return Some([String::new(), choosing]);
        }
        let authors = &self.shown()?.authors;
        let writer = authors.author(Role::Assistant, self.draft_speaker());
        let thinking = running.draft.as_ref().is_some_and(|draft| {
            matches!(draft.thought, Thought::Thinking) && !draft.reasoning.is_empty()
        });
        let doing = if thinking { "thinking" } else { "writing" };
        Some([
            writer.name.to_owned(),
            format!(" is {doing}\u{2026} {waited}"),
        ])
    }

    /// What a screen reader is told as each reply of a group's turn chain starts: "Name is
    /// replying", while that reply streams.
    pub fn replying_announcement(&self) -> Option<String> {
        self.open.turn.running()?;
        let authors = &self.shown()?.authors;
        let speaker = authors.author(Role::Assistant, Some(self.draft_speaker()?));
        Some(format!("{} is replying", speaker.name))
    }

    /// [`Self::writing_status`] as the last frame drew it.
    pub fn drawn_writing_status(&self) -> Option<&str> {
        self.drawn_status.as_deref()
    }

    /// The character of the session now shown, whom the composer's messages go to.
    fn addressee(&self) -> Option<&str> {
        self.shown()?.authors.character_name()
    }

    /// What a screen reader calls the composer.
    fn composer_name(&self) -> String {
        match self.addressee() {
            Some(character) => format!("Message {character}"),
            None => "Message".to_owned(),
        }
    }

    /// What the empty composer says: in a group how to choose who replies, and otherwise how to
    /// run a command, after naming the session's character if it has one.
    pub fn composer_placeholder(&self) -> String {
        match self.answerer() {
            Answerer::Cast => GROUP_PLACEHOLDER.to_owned(),
            Answerer::Solo => format!("{}, or / for commands", self.composer_name()),
        }
    }

    /// Whether the composer's round button, Send or Stop, has the keyboard focus.
    pub fn action_focused(&self, window: &Window) -> bool {
        self.action_focus.is_focused(window)
    }

    /// Applies a Macro result while its invocation is still the draft for a new user message.
    pub(crate) fn complete_macro(
        &mut self,
        invocation: &str,
        expansion: anyhow::Result<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_edit.is_some() || self.composer.read(cx).value().as_str() != invocation {
            return;
        }
        match expansion {
            // What the chat is at may have changed while the Macro was looked up.
            Ok(text) => match self.submitting(invocation, cx) {
                Ok(_) => self.send_message(text, None, window, cx),
                Err(blocked) => self.refuse_enter(blocked, cx),
            },
            Err(error) => self.show_note(error_chain(error.as_ref()), cx),
        }
    }

    /// The card with why nothing can be sent and the docked banner over it, and the context strip
    /// under it. The status line floats over the end of the message list, so that nothing moves
    /// when a reply starts, ends or fails. The failure line covers it, because an error can come
    /// while a reply runs. The open drawer floats on the card's top edge, over those lines and the
    /// docked banner; otherwise the "Who speaks next?" banner floats over them, where the list keeps
    /// room for it under the last message. The note floats on top of either.
    ///
    /// A docked banner and files can leave the list less than all this needs. What floats then
    /// reaches down over the docked banner, and never up over the title bar. The question
    /// covers none of the banner or takes its place. Room for a note over the question counts
    /// whether or not one is shown, so that a note moves nothing. Without the question a note may
    /// cover the lines.
    ///
    /// On the start screen the headline stands on the card, and everything said over the card floats
    /// on the headline, up to the chat pane's top.
    pub(super) fn composer_area(
        &mut self,
        mut unavailable: Option<Stateful<Div>>,
        docked: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.keep_up_with_refusals(cx);
        let start = self.on_start_screen();
        let list = self.list_bounds;
        let room_over_card = list
            .zip(self.card_top.get())
            .map(|(list, card_top)| card_top - list.top());
        let status = self.writer_and_activity(cx);
        self.drawn_status = status.as_ref().map(|parts| parts.concat());
        let background = cx.theme().background;
        let failure = self.failure_line(cx).or_else(|| self.unanswered_line(cx));
        let lines = self.floating_line_height(cx);
        let drawer = self.drawer_element(cx);
        let question = (!start && drawer.is_none())
            .then(|| self.who_speaks_next_banner(cx))
            .flatten();
        // All of its names, up to the card's top edge, past which they scroll.
        let question_least = question.as_ref().map_or(px(0.), |_| {
            let most = room_over_card.map_or(Pixels::MAX, |room| room - lines - note_room());
            self.open
                .who_speaks_room
                .min(most)
                .max(who_speaks_least_height())
        });
        // As the list was last painted.
        let reach_of =
            |needed: Pixels| list.map_or(px(0.), |list| (needed - list.size.height).max(px(0.)));
        let lacking = reach_of(lines + question_least + note_room());
        // Then the question takes the docked banner's place, because what showed of that would read
        // as part of the question. It keeps its room, so that no message moves.
        let replaces_docked = question.is_some() && lacking > px(0.);
        let docked_height = room_over_card
            .zip(list)
            .map_or(px(0.), |(room, list)| room - list.size.height);
        let reach = if lacking > px(0.) {
            lacking.max(docked_height)
        } else {
            lacking
        };
        // Alone, the lines leave the docked banner all they can of it.
        let lines_reach = if question.is_some() {
            reach
        } else {
            reach_of(lines)
        };
        self.list.set_covered(if start {
            px(0.)
        } else if question.is_some() {
            let most = list.map_or(Pixels::MAX, |list| {
                list.size.height + reach - lines - note_room()
            });
            lines - reach + self.open.who_speaks_room.min(most)
        } else {
            lines - lines_reach
        });
        let over_list = |line: Div, under: Pixels| {
            floating_layer()
                .mb(under - lines_reach)
                .bg(background)
                .child(line)
        };
        let under = self.edit_line_height();
        let status = status.map(|status| over_list(self.status_line(status, cx), under));
        let edit_line = self
            .composer_edit_line(cx)
            .map(|line| over_list(line, px(0.)));
        let mut note = self
            .open
            .note
            .as_ref()
            .map(|note| note_element(note.text.clone(), cx));
        let over_card = drawer.map(|drawer| {
            // The drawer takes the banner's place and reaches up to the chat pane's top.
            floating_layer()
                .when_some(room_over_card, |layer, room| layer.max_h(room))
                .children(note.take())
                .child(drawer)
        });
        let (over_messages, failure) = if start {
            let said: Vec<AnyElement> = note
                .map(|note| note.flex_shrink_0().into_any_element())
                .into_iter()
                .chain(failure.map(|failure| failure.flex_shrink_0().into_any_element()))
                .chain(self.refusal_list(cx).map(|list| {
                    list.flex_shrink_0()
                        .gap(BANNER_GAP)
                        .px(STATUS_PADDING_X)
                        .into_any_element()
                }))
                .collect();
            let layer = floating_layer()
                .when_some(room_over_card, |layer, room| layer.max_h(room))
                .when(!said.is_empty(), |layer| {
                    // In a short pane these scroll, so the headline keeps its place on the card.
                    layer.child(
                        v_flex()
                            .id("start-said")
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.rooms.said)
                            .gap(BANNER_GAP)
                            .children(said),
                    )
                })
                .children(unavailable.take())
                .child(headline().flex_shrink_0());
            (Some(layer), None)
        } else {
            let shown = note.is_some() || question.is_some();
            let room = list.map(|list| list.size.height + reach - lines);
            let layer = floating_layer()
                .mb(lines - reach)
                .when_some(room, |layer, room| layer.max_h(room))
                .children(note.map(|note| note.min_h_0().overflow_y_scroll()))
                .children(question.map(|question| {
                    // The names scroll in what the note's room leaves.
                    question
                        .flex_shrink_0()
                        .when_some(room, |question, room| question.max_h(room - note_room()))
                }));
            (
                shown.then_some(layer),
                failure.map(|line| over_list(line, under)),
            )
        };
        let card_top = self.card_top.clone();
        v_flex()
            .gap(COMPOSER_GAP)
            .child(
                v_flex()
                    .relative()
                    .children(unavailable)
                    .children(
                        docked.map(|docked| {
                            div().when(replaces_docked, Styled::invisible).child(docked)
                        }),
                    )
                    .children(status)
                    .children(failure)
                    .children(edit_line)
                    // After the docked banner, so that it is drawn over what it covers of it.
                    .children(over_messages)
                    .child(
                        v_flex()
                            .relative()
                            .on_children_prepainted(move |bounds, _, _| {
                                card_top.set(bounds.first().map(|bounds| bounds.top()));
                            })
                            .child(self.composer_card(window, cx))
                            .children(over_card),
                    ),
            )
            .child(self.context_strip_row(window, cx))
            .when(start, |area| area.child(choose_character(cx)))
    }

    /// The line that asks for the reply to the last message, when that is the user's and nothing
    /// is going to answer it: nothing runs or failed, and a reply could be asked for now. It is
    /// read from the state, so it is there again after a restart or a change of session.
    fn unanswered_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.is_unanswered(cx) {
            return None;
        }
        let text = div()
            .flex_1()
            .min_w_0()
            .text_size(SECONDARY_SIZE)
            .text_color(cx.theme().muted_foreground)
            .child(NO_REPLY_YET);
        let retry = (RETRY_SELECTOR, Self::last_reply_button("Retry", cx));
        Some(line_with_buttons(text, [retry]).debug_selector(|| UNANSWERED_SELECTOR.to_owned()))
    }

    /// The button that asks for the reply to the last message.
    fn last_reply_button(label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new(RETRY_SELECTOR)
            .label(label)
            .on_click(cx.listener(|view, _, window, cx| {
                view.begin(Asked::LastReply, window, cx);
            }))
    }

    /// Whether the line that says there is no reply is the one over the composer. A failure's line
    /// stands there instead.
    fn is_unanswered(&self, cx: &App) -> bool {
        self.open.failure.is_none() && self.awaits_reply(cx)
    }

    /// Whether the last message is the user's and nothing is going to answer it.
    fn awaits_reply(&self, cx: &App) -> bool {
        matches!(self.open.turn, TurnState::Idle)
            && self.composer_edit.is_none()
            && self.who_speaks_next().is_none()
            && self
                .messages()
                .last()
                .is_some_and(|message| message.role == Role::User)
            && self.holds_request(cx).is_none()
    }

    /// The height of the lines over the composer, the edit's under the one about the reply,
    /// which the banner and the note stand clear of.
    fn floating_line_height(&self, cx: &App) -> Pixels {
        let about_the_reply = if self.open.failure.is_some() || self.is_unanswered(cx) {
            FAILURE_HEIGHT
        } else if self.drawn_status.is_some() {
            STATUS_HEIGHT
        } else {
            px(0.)
        };
        about_the_reply + self.edit_line_height()
    }

    fn edit_line_height(&self) -> Pixels {
        if self.composer_edit.is_some() {
            STATUS_HEIGHT
        } else {
            px(0.)
        }
    }

    /// Whether files dragged from the platform are over the composer now.
    pub fn file_drag_over_composer(&self) -> bool {
        self.file_drag_over_composer
    }

    /// The docked card grows with what it holds. The start screen's has one height, where the text
    /// and the files scroll.
    fn composer_card(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let start = self.on_start_screen();
        let paste = self.paste_row(cx);
        let refusals = if start { None } else { self.refusal_list(cx) };
        let attachments = self.attachment_area(refusals, cx);
        let rows = if !start {
            DOCKED_ROWS
        } else {
            let holds_files = paste.is_some() || attachments.is_some();
            let rows = start_rows(window) - if holds_files { START_FILE_ROWS } else { 0 };
            (rows, rows)
        };
        if self.composer_rows != rows {
            self.composer_rows = rows;
            self.composer
                .update(cx, |input, cx| input.set_auto_grow(rows.0, rows.1, cx));
        }
        let theme = cx.theme();
        let (background, border) = (theme.background, theme.border);
        let shadow = BoxShadow::new(
            px(0.),
            CARD_SHADOW_OFFSET_Y,
            hsla(0., 0., 0., CARD_SHADOW_ALPHA),
        )
        .blur_radius(CARD_SHADOW_BLUR);
        let card = v_flex()
            .debug_selector(|| COMPOSER_CARD_SELECTOR.to_owned())
            .bg(background)
            .border(CARD_BORDER)
            .border_color(border)
            .rounded(CARD_RADIUS)
            .overflow_hidden()
            .shadow(vec![shadow])
            .when(start, |card| card.h(start_card_height(window)))
            // Escape from anywhere in the card, the text or a file, cancels an edit open in it.
            .on_action(cx.listener(|view, _: &Escape, window, cx| {
                if view.is_editing_in_composer() {
                    view.end_composer_edit(window, cx);
                    window.focus(&view.composer_focus(cx), cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_drag_move(
                cx.listener(|view, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    if view.file_drag_over_composer != over {
                        view.file_drag_over_composer = over;
                        cx.notify();
                    }
                }),
            )
            .child(self.composer_body(cx).when(start, |body| body.flex_1()))
            .map(|card| {
                // The start screen's card has one height, where the offer to attach a long paste
                // scrolls with the files.
                let (over_files, among_files, most) = if start {
                    (None, paste, START_FILE_ROWS * TYPED_LINE_HEIGHT)
                } else {
                    (paste, None, docked_files_height())
                };
                card.children(over_files).child(
                    v_flex()
                        .id(FILES_SELECTOR)
                        .debug_selector(|| FILES_SELECTOR.to_owned())
                        .flex_shrink_0()
                        .max_h(most)
                        .overflow_y_scroll()
                        .track_scroll(&self.rooms.files)
                        .children(among_files)
                        .children(attachments),
                )
            })
            .child(self.composer_footer(cx));
        self.with_drop_prompt(card, cx)
    }

    /// The empty composer's text, over the line that typing starts on. The text area's own
    /// placeholder is cut in the middle of a letter where it is wider than the field.
    fn placeholder_line(&self, cx: &App) -> Div {
        div()
            .debug_selector(|| PLACEHOLDER_SELECTOR.to_owned())
            .absolute()
            .top(BODY_PADDING_TOP)
            .left(BODY_PADDING_X)
            .right(BODY_PADDING_X)
            .truncate()
            .text_size(cx.theme().font_size)
            .line_height(TYPED_LINE_HEIGHT)
            .text_color(cx.theme().muted_foreground)
            .child(self.composer_placeholder())
    }

    fn composer_body(&self, cx: &mut Context<Self>) -> Div {
        let placeholder = self
            .composer
            .read(cx)
            .value()
            .is_empty()
            .then(|| self.placeholder_line(cx));
        div()
            .debug_selector(|| COMPOSER_SELECTOR.to_owned())
            .relative()
            .pt(BODY_PADDING_TOP - FIELD_SIZE.input_py())
            .pb(BODY_PADDING_BOTTOM - FIELD_SIZE.input_py())
            .px(BODY_PADDING_X - FIELD_SIZE.input_px())
            // The padding around the field has no border to tell it apart from the field.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| {
                    window.focus(&view.composer_focus(cx), cx);
                    window.prevent_default();
                }),
            )
            .capture_action(cx.listener(|view, _: &MoveUp, _, cx| {
                view.move_in_drawer(-1, cx);
            }))
            .capture_action(cx.listener(|view, _: &MoveDown, _, cx| {
                view.move_in_drawer(1, cx);
            }))
            .capture_action(cx.listener(|view, enter: &Enter, window, cx| {
                view.enter_in_composer(enter, window, cx);
            }))
            .capture_action(cx.listener(|view, _: &IndentInline, window, cx| {
                view.tab_in_composer(window, cx);
            }))
            .capture_action(cx.listener(|view, _: &Escape, window, cx| {
                view.escape_drawer(window, cx);
            }))
            .children(placeholder)
            .child(
                Textarea::new(&self.composer)
                    .on_paste({
                        let view = cx.weak_entity();
                        move |item, window, cx| {
                            view.update(cx, |view, cx| view.paste_into_composer(item, window, cx))
                                .unwrap_or(false)
                        }
                    })
                    .appearance(false)
                    .with_size(FIELD_SIZE)
                    .text_size(cx.theme().font_size)
                    .line_height(TYPED_LINE_HEIGHT)
                    .aria_label(self.composer_name()),
            )
    }

    /// The paperclip, the chips pushed to the right, and the round button after them.
    fn composer_footer(&self, cx: &mut Context<Self>) -> Div {
        let action = if self.is_generating() {
            self.stop_button(cx)
        } else {
            self.send_button(cx)
        };
        h_flex()
            .min_h(FOOTER_MIN_HEIGHT)
            .px(FOOTER_PADDING)
            .pb(FOOTER_PADDING)
            .gap(FOOTER_GAP)
            .items_center()
            .children(self.attach_button(cx))
            .child(div().flex_1().min_w_0().child(self.chips.clone()))
            .child(action)
    }

    /// The round button's shape and focus, which Send and Stop share.
    fn round_button(&self, id: &'static str) -> Button {
        Button::new(id)
            .track_focus(&self.action_focus)
            .size(ACTION_SIZE)
            .p_0()
            .rounded(ACTION_RADIUS)
    }

    fn send_button(&self, cx: &mut Context<Self>) -> Div {
        let unavailable = self.send_unavailable_reason(cx);
        let enabled = unavailable.is_none();
        let theme = cx.theme();
        let arrow = if enabled {
            theme.primary_foreground
        } else {
            theme.muted_foreground
        };
        let disabled_fill = theme.secondary;
        let button = self
            .round_button(SEND_SELECTOR)
            .primary()
            .when(!enabled, |button| button.bg(disabled_fill))
            .disabled(!enabled)
            .accessibility_label("Send")
            // The toolkit gives a button its tooltip as its accessible description.
            .when_some(unavailable, |button, reason| button.tooltip(reason))
            .child(
                Icon::new(IconName::ArrowUp)
                    .with_size(ACTION_ICON_SIZE)
                    .text_color(arrow),
            )
            .on_click(cx.listener(|view, _, window, cx| {
                view.act(view.enter_does(cx), window, cx);
            }));
        div()
            .flex_shrink_0()
            .debug_selector(|| SEND_SELECTOR.to_owned())
            .child(button)
    }

    fn stop_button(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fill, square) = (theme.danger, theme.danger_foreground);
        // The toolkit's danger button is a pale tint of the colour, and the design's is solid.
        let solid = ButtonCustomVariant::new(cx)
            .color(fill)
            .foreground(square)
            .hover(theme.danger_hover)
            .active(theme.danger_active);
        let button = self
            .round_button(STOP_SELECTOR)
            .custom(solid)
            .bg(fill)
            .accessibility_label("Stop")
            .child(
                div()
                    .size(STOP_SQUARE_SIZE)
                    .rounded(STOP_SQUARE_RADIUS)
                    .bg(square),
            )
            .on_click(cx.listener(|view, click: &ClickEvent, _, _| {
                // Stop takes Send's place, so the rest of a double-click on Send lands here.
                if click.click_count() <= 1 {
                    view.stop_generation();
                }
            }));
        div()
            .flex_shrink_0()
            .debug_selector(|| STOP_SELECTOR.to_owned())
            .child(button)
    }

    /// Why the last request gave no whole reply, or what the user did failed, with a Retry when a
    /// reply can be asked for: the one that failed, else the one the last message still waits
    /// for. While the reply on screen is not saved, its Save stands there instead: a new reply
    /// would take that one's place. To the left of that button is Open Settings, when what sets the
    /// failure right is on the Connection page. A narrow line shows its icon alone, which leaves
    /// room for the words.
    fn failure_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        let failure = self.open.failure.as_ref()?;
        let button = if self.is_draft_unsaved() {
            let save = Button::new(SAVE_UNSAVED_SELECTOR)
                .label("Save")
                .disabled(self.open.turn.is_saving_reply() || self.open.condensing.is_some())
                .on_click(cx.listener(|view, _, _, cx| view.save_unsaved_reply(cx)));
            Some((SAVE_UNSAVED_SELECTOR, save))
        } else if failure.retry.is_some() {
            let retry = Button::new(RETRY_SELECTOR)
                .label("Retry")
                .on_click(cx.listener(|view, _, window, cx| view.retry_failed(window, cx)));
            Some((RETRY_SELECTOR, retry))
        } else {
            // The failure may be of something else, such as a fork, which this does not repeat.
            self.awaits_reply(cx).then(|| {
                let retry = Self::last_reply_button("Retry reply", cx);
                (RETRY_SELECTOR, retry)
            })
        };
        let reason = summed_up_line(
            CHAT_ERROR_SELECTOR,
            FAILURE_REPORT_TITLE,
            failure.reason.clone(),
            failure.report.clone(),
            Tone::Failed,
        )
        .two_lines();
        let settings = failure.set_right_in_connection_settings.then(|| {
            Button::new(FAILURE_SETTINGS_SELECTOR)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatViewEvent::OpenConnectionSettings)))
        });
        let line = container_query(move |line, _, _| {
            let settings = settings.map(|button| {
                let button = if line.width >= LABELLED_ROW_MIN_WIDTH {
                    button.label(OPEN_SETTINGS)
                } else {
                    button
                        .icon(IconName::Settings)
                        .tooltip(OPEN_SETTINGS)
                        .accessibility_label(OPEN_SETTINGS)
                };
                (FAILURE_SETTINGS_SELECTOR, button)
            });
            line_with_buttons(reason, settings.into_iter().chain(button)).w_full()
        });
        Some(div().h(FAILURE_HEIGHT).child(line))
    }

    fn status_line(&self, [writer, activity]: [String; 2], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        h_flex()
            .debug_selector(|| WRITING_STATUS_SELECTOR.to_owned())
            .h(STATUS_HEIGHT)
            .px(STATUS_PADDING_X)
            .pb(STATUS_PADDING_BOTTOM)
            .gap(STATUS_GAP)
            .items_center()
            .text_size(SECONDARY_SIZE)
            .line_height(STATUS_LINE_HEIGHT)
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .min_w_0()
                    .child(div().min_w_0().truncate().child(writer))
                    .child(
                        div()
                            .debug_selector(|| WRITING_ACTIVITY_SELECTOR.to_owned())
                            .flex_shrink_0()
                            .child(activity),
                    ),
            )
            .when_some(self.replying_announcement(), |line, announcement| {
                line.child(
                    div()
                        .id(REPLYING_STATUS_SELECTOR)
                        .role(gpui::Role::Status)
                        .aria_label(announcement)
                        .debug_selector(|| REPLYING_STATUS_SELECTOR.to_owned()),
                )
            })
    }

    fn context_strip_row(&self, window: &Window, cx: &App) -> Div {
        h_flex()
            .flex_wrap()
            .items_start()
            .gap_x(STRIP_GAP)
            .px(STRIP_PADDING_X)
            .text_size(CONTEXT_STRIP_SIZE)
            .line_height(STRIP_LINE_HEIGHT)
            .text_color(cx.theme().muted_foreground)
            // Whether a narrow chat puts the hint under the count depends on these two widths alone,
            // and the count keeps its line while there is none, so that nothing over them moves when
            // what they read changes.
            .child(
                div()
                    .debug_selector(|| CONTEXT_STRIP_SELECTOR.to_owned())
                    .flex_none()
                    .w(COUNT_WIDTH)
                    .h(STRIP_LINE_HEIGHT)
                    .whitespace_nowrap()
                    .children(self.context_strip()),
            )
            .child(
                div()
                    .flex_1()
                    .flex_basis(HINT_WIDTH)
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .debug_selector(|| SEND_HINT_SELECTOR.to_owned())
                    .child(self.hint_line(window, cx)),
            )
    }

    /// What Enter does, or, as an alert in the warning colour, why it just did nothing.
    fn hint_line(&self, window: &Window, cx: &App) -> AnyElement {
        let hint = self.enter_hint(window, cx);
        if self.open.refused.as_ref() != Some(&hint) {
            return hint.into_any_element();
        }
        div()
            .id(REFUSED_HINT_ID)
            .role(gpui::Role::Alert)
            .aria_label(hint.clone())
            .truncate()
            .text_color(cx.theme().warning)
            .child(hint)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::context_strip_label;

    #[test]
    fn the_context_strip_separates_thousands_and_names_a_limit_only_when_there_is_one() {
        for (tokens, limit, expected) in [
            (Some(0), None, "0 tokens"),
            (Some(999), None, "999 tokens"),
            (Some(1000), None, "1,000 tokens"),
            (Some(1284), Some(8192), "1,284 / 8,192 tokens"),
            (Some(7), Some(512), "7 / 512 tokens"),
            (Some(100_005), Some(131_072), "100,005 / 131,072 tokens"),
            (
                Some(1_234_567),
                Some(2_000_000),
                "1,234,567 / 2,000,000 tokens",
            ),
        ] {
            assert_eq!(context_strip_label(tokens, limit), expected);
        }
    }

    #[test]
    fn an_uncounted_prompt_reads_as_an_ellipsis_not_as_none() {
        assert_eq!(context_strip_label(None, None), "\u{2026} tokens");
    }
}
