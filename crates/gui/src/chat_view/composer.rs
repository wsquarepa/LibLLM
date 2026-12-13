//! The composer: the card that holds the text and the chips, the line over it while a reply
//! generates, and the context strip under it.

use adamantine_app::condensing::CONDENSING_STATUS;
use adamantine_core::session::Role;
use adamantine_core::text::error_chain;
use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, Div, DragMoveEvent, ExternalPaths, FontWeight,
    InteractiveElement as _, MouseButton, ParentElement as _, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, hsla, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Textarea};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::dock::{CHARACTER_DELETED, floating_layer, note_element};
use super::{
    Answerer, CHAT_ERROR_DETAILS_SELECTOR, CHAT_ERROR_SELECTOR, COMPOSER_CARD_SELECTOR,
    COMPOSER_SELECTOR, CONTEXT_STRIP_SELECTOR, ChatView, REPLYING_STATUS_SELECTOR, RETRY_SELECTOR,
    SEND_HINT_SELECTOR, SEND_SELECTOR, STATUS_STOP_SELECTOR, STOP_SELECTOR,
    WRITING_STATUS_SELECTOR,
};
use crate::dialog_controls::ErrorLine;
use crate::theme::type_scale::{CONTEXT_STRIP_SIZE, SECONDARY_SIZE};

const CARD_RADIUS: Pixels = px(16.);
const CARD_SHADOW_OFFSET_Y: Pixels = px(1.);
/// GPUI takes a shadow's blur as the Gaussian's deviation, half of the design's 3 px radius.
const CARD_SHADOW_BLUR: Pixels = px(1.5);
const CARD_SHADOW_ALPHA: f32 = 0.06;
const BODY_MIN_HEIGHT: Pixels = px(52.);
const BODY_PADDING_TOP: Pixels = px(14.);
const BODY_PADDING_BOTTOM: Pixels = px(6.);
const BODY_PADDING_X: Pixels = px(16.);
/// The text field's size, whose own padding the body's padding makes up to the design's.
const FIELD_SIZE: Size = Size::Small;
const TYPED_LINE_HEIGHT: Pixels = px(21.);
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
const STATUS_DOT_SIZE: Pixels = px(6.);
/// Two lines of words. What this is over [`STATUS_HEIGHT`] is less than a row keeps empty under
/// its text.
const FAILURE_HEIGHT: Pixels = px(36.);
const FAILURE_PADDING_BOTTOM: Pixels = px(5.);
const STRIP_PADDING_X: Pixels = px(8.);
const STRIP_GAP: Pixels = px(8.);
const STRIP_LINE_HEIGHT: Pixels = px(15.);
/// The space between the card, the strip under it and the suggestions over it.
const COMPOSER_GAP: Pixels = px(6.);

const FAILURE_REPORT_TITLE: &str = "What went wrong";
const STATUS_STOP_LABEL: &str = "Stop (Esc)";
/// Stands in the context strip for a count not known yet.
const UNCOUNTED: &str = "\u{2026}";
const STATUS_SEPARATOR: &str = "\u{b7}";
/// Why Send is disabled while the chat has no connection and nothing says why.
const NOT_CONNECTED_REASON: &str = "The app is not connected to a server.";
const EMPTY_DRAFT_REASON: &str = "Type a message to send it.";
const READING_ATTACHMENTS_REASON: &str = "Wait for the attached files to be read.";
const MOVING_BRANCH_REASON: &str = "Wait for the Branch to be stored.";
/// What the placeholder says after naming the character.
const PLACEHOLDER_HINTS: &str = "   / commands  \u{b7}  @ mention";
const ENTER_SENDS_HINT: &str = "Enter to send \u{b7} Shift+Enter for a new line";
/// With "Send with Enter" off Shift+Enter sends too, but the platform's primary modifier with
/// Enter sends whatever the setting, so it is the one named.
const MODIFIER_ENTER_SENDS_HINT: &str = if cfg!(target_os = "macos") {
    "Cmd+Enter to send \u{b7} Enter for a new line"
} else {
    "Ctrl+Enter to send \u{b7} Enter for a new line"
};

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

/// `label`, followed by how many attached files it leaves out because they have no count.
fn with_uncounted_files(label: String, uncounted: usize) -> String {
    match uncounted {
        0 => label,
        1 => format!("{label} {STATUS_SEPARATOR} 1 file not counted"),
        files => format!("{label} {STATUS_SEPARATOR} {files} files not counted"),
    }
}

fn send_hint_for(send_with_enter: bool) -> &'static str {
    if send_with_enter {
        ENTER_SENDS_HINT
    } else {
        MODIFIER_ENTER_SENDS_HINT
    }
}

/// What the empty composer says in a session with `character`, or in one without.
pub(super) fn placeholder_for(character: Option<&str>) -> SharedString {
    character.map_or_else(
        || "Message\u{2026}".into(),
        |name| format!("Message {name}\u{2026}{PLACEHOLDER_HINTS}").into(),
    )
}

fn writing_label(name: &str, seconds: u64) -> String {
    format!("{name} is writing\u{2026} {seconds}s")
}

fn choosing_label(seconds: u64) -> String {
    format!("Choosing who speaks\u{2026} {seconds}s")
}

impl ChatView {
    /// The token count under the composer, as the context strip shows it: the next prompt's
    /// tokens, with those of each file attached to the draft added, against
    /// [`NextPrompt::context_limit`], the limit that prompt is trimmed to, which a server's
    /// report can only lower from the configured size. A prompt not yet counted, as in a chat
    /// with no session or no connection, shows an ellipsis for its count and no limit. Files
    /// kept by an edit that could not be counted are named after the count, which leaves them
    /// out.
    ///
    /// [`NextPrompt::context_limit`]: adamantine_app::chat::NextPrompt::context_limit
    pub fn context_strip(&self) -> String {
        let tokens = self
            .prompt_tokens
            .map(|tokens| tokens + self.attachments.tokens());
        with_uncounted_files(
            context_strip_label(tokens, self.context_limit),
            self.attachments.uncounted(),
        )
    }

    /// The hint under the composer that says which keys send.
    pub fn send_hint(&self) -> &'static str {
        send_hint_for(self.send_with_enter)
    }

    /// The text of the line over the composer for as long as a request that asks for a reply
    /// runs. Between a group's replies, while its turn chain has no reply streaming, it says the
    /// next speaker is being chosen; a solo reply streams from the request's start.
    pub fn writing_status(&self, cx: &App) -> Option<String> {
        let generation = self
            .generation
            .as_ref()
            .filter(|generation| generation.request.ask().is_some())?;
        if self.waits_for_summary() {
            return Some(CONDENSING_STATUS.to_owned());
        }
        let seconds = cx
            .background_executor()
            .now()
            .saturating_duration_since(generation.started_at)
            .as_secs();
        let writer = match (&self.draft_speaker, &self.shown) {
            (Some(speaker), _) => &speaker.name,
            (None, _) if self.draft.is_none() && self.answerer() == Answerer::Cast => {
                return Some(choosing_label(seconds));
            }
            (None, Some(shown)) => shown.authors.author(Role::Assistant, None).name,
            (None, None) => "",
        };
        Some(writing_label(writer, seconds))
    }

    /// What a screen reader is told as each reply of a group's turn chain starts: "Name is
    /// replying", while that reply streams.
    pub fn replying_announcement(&self) -> Option<String> {
        self.generation.as_ref()?;
        self.draft_speaker
            .as_ref()
            .map(|speaker| format!("{} is replying", speaker.name))
    }

    /// [`Self::writing_status`] as the last frame drew it.
    pub fn drawn_writing_status(&self) -> Option<&str> {
        self.drawn_status.as_deref()
    }

    /// What the empty composer says.
    pub fn composer_placeholder(&self, cx: &App) -> String {
        self.composer
            .read(cx)
            .presentation()
            .placeholder()
            .to_string()
    }

    /// Whether the composer's round button, Send or Stop, has the keyboard focus.
    pub fn action_focused(&self, window: &Window) -> bool {
        self.action_focus.is_focused(window)
    }

    /// Makes the composer's placeholder name the character of the session now shown, once the
    /// update under way has ended, because the text area takes a placeholder only with its
    /// window.
    pub(super) fn sync_placeholder(&self, cx: &mut Context<Self>) {
        let character = self
            .shown
            .as_ref()
            .and_then(|shown| shown.authors.character_name());
        let placeholder = placeholder_for(character);
        if *self.composer.read(cx).presentation().placeholder() == placeholder {
            return;
        }
        let (composer, window) = (self.composer.clone(), self.window);
        cx.defer(move |cx| {
            // A window that has closed has no composer left to update.
            window
                .update(cx, |_, window, cx| {
                    composer.update(cx, |composer, cx| {
                        composer.set_placeholder(placeholder, window, cx);
                    });
                })
                .ok();
        });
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
            Ok(text) => self.send_message(text, None, window, cx),
            Err(error) => self.show_note(error_chain(error.as_ref()), cx),
        }
    }

    /// Why Send is disabled, which is its accessible description, or `None` while it sends.
    pub fn send_unavailable_reason(&self, cx: &App) -> Option<SharedString> {
        if self.connection.is_none() {
            Some(
                self.unavailable
                    .clone()
                    .unwrap_or_else(|| NOT_CONNECTED_REASON.into()),
            )
        } else if self.character_deleted(cx) {
            Some(CHARACTER_DELETED.into())
        } else if self.path_writes > 0 {
            Some(MOVING_BRANCH_REASON.into())
        } else if self.attachments.is_reading() {
            Some(READING_ATTACHMENTS_REASON.into())
        } else if self.composer.read(cx).value().trim().is_empty() {
            Some(EMPTY_DRAFT_REASON.into())
        } else {
            None
        }
    }

    /// The card with why nothing can be sent and the docked banner over it, and the context strip
    /// under it. The status line floats over the end of the message list, so that nothing moves
    /// when a reply starts, ends or fails. The failure line covers it, because an error can come
    /// while a reply runs. An open command or mention drawer floats on the card's top edge, over
    /// those lines and the docked banner; otherwise the "Who speaks next?" banner floats over the
    /// messages above them. The note floats on top of either.
    pub(super) fn composer_area(
        &mut self,
        unavailable: Option<Div>,
        docked: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        self.drawn_status = self.writing_status(cx);
        let list = self.list_bounds.get();
        let background = cx.theme().background;
        // A docked banner can leave the list less than the line's height, as the list was last
        // painted. The line then covers the top of the banner, not the title bar.
        let over_list = |line: Div, height: Pixels| {
            let missing = list.map_or(px(0.), |list| (height - list.size.height).max(px(0.)));
            floating_layer().mb(-missing).bg(background).child(line)
        };
        let status = self
            .drawn_status
            .clone()
            .map(|status| over_list(self.status_line(status, cx), STATUS_HEIGHT));
        let failure = self
            .failure_line(cx)
            .map(|line| over_list(line, FAILURE_HEIGHT));
        let edit_line = self.composer_edit_line(cx);
        let note = self.note.clone().map(|note| note_element(note, cx));
        let drawers: Vec<_> = self
            .drawer_element(cx)
            .into_iter()
            .chain(self.mention_drawer_element(cx))
            .collect();
        let (over_messages, over_card) = if drawers.is_empty() {
            let banner = self.who_speaks_next_banner(cx);
            let shown = note.is_some() || banner.is_some();
            let layer = floating_layer()
                .mb(self.floating_line_height())
                .children(note)
                .children(banner);
            (shown.then_some(layer), None)
        } else {
            // A drawer answers what the banner asks, so it takes the banner's place while open.
            // It reaches as far as the chat pane's top, as the card was last painted.
            let room = list.zip(self.card_top.get());
            let layer = floating_layer()
                .when_some(room, |layer, (list, card_top)| {
                    layer.max_h(card_top - list.top())
                })
                .children(note)
                .children(drawers);
            (None, Some(layer))
        };
        let card_top = self.card_top.clone();
        v_flex()
            .gap(COMPOSER_GAP)
            .child(
                v_flex()
                    .relative()
                    .children(over_messages)
                    .children(unavailable)
                    .children(docked)
                    .children(status)
                    .children(failure)
                    .children(edit_line)
                    .child(
                        v_flex()
                            .relative()
                            .on_children_prepainted(move |bounds, _, _| {
                                card_top.set(bounds.first().map(|bounds| bounds.top()));
                            })
                            .child(self.composer_card(cx))
                            .children(over_card),
                    ),
            )
            .child(self.context_strip_row(cx))
    }

    /// The height of the line over the composer, which the banner and the note stand clear of.
    fn floating_line_height(&self) -> Pixels {
        if self.failure.is_some() {
            FAILURE_HEIGHT
        } else if self.drawn_status.is_some() {
            STATUS_HEIGHT
        } else {
            px(0.)
        }
    }

    /// Whether files dragged from the platform are over the composer now.
    pub fn file_drag_over_composer(&self) -> bool {
        self.file_drag_over_composer
    }

    fn composer_card(&self, cx: &mut Context<Self>) -> Div {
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
            .border_1()
            .border_color(border)
            .rounded(CARD_RADIUS)
            .overflow_hidden()
            .shadow(vec![shadow])
            // Escape from anywhere in the card, the text or a file, cancels an edit open in it.
            .on_action(cx.listener(|view, _: &Escape, window, cx| {
                if view.is_editing_in_composer() {
                    view.cancel_composer_edit(window, cx);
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
            .child(self.composer_body(cx))
            .children(self.paste_row(cx))
            .children(self.attachment_area(cx))
            .child(self.composer_footer(cx));
        self.with_drop_prompt(card, cx)
    }

    fn composer_body(&self, cx: &mut Context<Self>) -> Div {
        div()
            .debug_selector(|| COMPOSER_SELECTOR.to_owned())
            .min_h(BODY_MIN_HEIGHT)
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
                view.move_suggestion(-1, cx);
            }))
            .capture_action(cx.listener(|view, _: &MoveDown, _, cx| {
                view.move_suggestion(1, cx);
            }))
            .capture_action(cx.listener(|view, enter: &Enter, window, cx| {
                view.enter_in_composer(enter, window, cx);
            }))
            .capture_action(cx.listener(|view, _: &IndentInline, window, cx| {
                view.tab_in_suggestions(window, cx);
            }))
            .capture_action(cx.listener(|view, _: &Escape, _, cx| {
                view.close_suggestions(cx);
            }))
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
                    .aria_label("Message"),
            )
    }

    /// The paperclip, the chips pushed to the right, and the round button after them.
    fn composer_footer(&self, cx: &mut Context<Self>) -> Div {
        let action = if self.generation.is_some() {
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
        let disabled_fill = theme.foreground;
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
            .on_click(cx.listener(|view, _, window, cx| view.submit_composer(window, cx)));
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
            .on_click(cx.listener(|view, click: &ClickEvent, _, cx| {
                // Stop takes Send's place, so the rest of a double-click on Send lands here.
                if click.click_count() <= 1 {
                    view.stop_generation(cx);
                }
            }));
        div()
            .flex_shrink_0()
            .debug_selector(|| STOP_SELECTOR.to_owned())
            .child(button)
    }

    /// Why the last request gave no whole reply, with a Retry when the reply can be asked for
    /// again.
    fn failure_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        let failure = self.failure.as_ref()?;
        let retry = failure.retry.as_ref().map(|_| {
            div()
                .flex_shrink_0()
                .debug_selector(|| RETRY_SELECTOR.to_owned())
                .child(
                    Button::new(RETRY_SELECTOR)
                        .label("Retry")
                        .on_click(cx.listener(|view, _, window, cx| view.retry_failed(window, cx))),
                )
        });
        Some(
            h_flex()
                .h(FAILURE_HEIGHT)
                .px(STATUS_PADDING_X)
                .pb(FAILURE_PADDING_BOTTOM)
                .gap(STATUS_GAP)
                .child(ErrorLine {
                    selector: CHAT_ERROR_SELECTOR,
                    details_selector: CHAT_ERROR_DETAILS_SELECTOR,
                    title: FAILURE_REPORT_TITLE,
                    reason: failure.reason.clone(),
                    report: failure.report.clone(),
                })
                .children(retry),
        )
    }

    fn status_line(&self, status: String, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let stop = Button::new(STATUS_STOP_SELECTOR)
            .text()
            // Escape and the round button already stop from the keyboard, and a stop here
            // would come before the field in the Tab order.
            .tab_stop(false)
            .accessibility_label(STATUS_STOP_LABEL)
            .child(
                div()
                    .text_size(SECONDARY_SIZE)
                    .line_height(STATUS_LINE_HEIGHT)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(STATUS_STOP_LABEL),
            )
            .on_click(cx.listener(|view, _, _, cx| view.stop_generation(cx)));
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
                div()
                    .size(STATUS_DOT_SIZE)
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(theme.success),
            )
            .child(div().min_w_0().truncate().child(status))
            .when_some(self.replying_announcement(), |line, announcement| {
                line.child(
                    div()
                        .id(REPLYING_STATUS_SELECTOR)
                        .role(gpui::Role::Status)
                        .aria_label(announcement)
                        .debug_selector(|| REPLYING_STATUS_SELECTOR.to_owned()),
                )
            })
            .child(STATUS_SEPARATOR)
            .child(
                div()
                    .flex_shrink_0()
                    .debug_selector(|| STATUS_STOP_SELECTOR.to_owned())
                    .child(stop),
            )
    }

    fn context_strip_row(&self, cx: &App) -> Div {
        h_flex()
            .flex_wrap()
            .items_start()
            .gap_x(STRIP_GAP)
            .px(STRIP_PADDING_X)
            .text_size(CONTEXT_STRIP_SIZE)
            .line_height(STRIP_LINE_HEIGHT)
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .debug_selector(|| CONTEXT_STRIP_SELECTOR.to_owned())
                    .child(self.context_strip()),
            )
            // A narrow chat wraps the hint under the count, still against the right edge.
            .child(
                div()
                    .ml_auto()
                    .debug_selector(|| SEND_HINT_SELECTOR.to_owned())
                    .child(self.send_hint()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{context_strip_label, with_uncounted_files};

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
    fn files_with_no_count_are_named_after_the_count_that_leaves_them_out() {
        let label = || "14 / 8,192 tokens".to_owned();
        assert_eq!(with_uncounted_files(label(), 0), "14 / 8,192 tokens");
        assert_eq!(
            with_uncounted_files(label(), 1),
            "14 / 8,192 tokens \u{b7} 1 file not counted"
        );
        assert_eq!(
            with_uncounted_files(label(), 3),
            "14 / 8,192 tokens \u{b7} 3 files not counted"
        );
    }

    #[test]
    fn an_uncounted_prompt_reads_as_an_ellipsis_not_as_none() {
        assert_eq!(context_strip_label(None, None), "\u{2026} tokens");
    }
}
