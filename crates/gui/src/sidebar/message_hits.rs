//! The Messages group of the sidebar's search: the hint below three characters, the full-text
//! hits under the Sessions group with their rows, the inline query error, "No matches" and the
//! line saying why a chosen hit did not open.
//!
//! The sidebar asks for a search with [`SidebarEvent::SearchMessages`] once the query has rested
//! for 150 ms; [`AppView`](crate::app_view::AppView) runs it and hands the outcome back to the
//! sidebar.

use std::ops::Range;
use std::time::{Duration, SystemTime};

use adamantine_app::message_header::AuthoredHit;
use adamantine_app::sessions_store::age_label_since;
use adamantine_storage::search::{DEFAULT_MAX_HITS, HighlightSegment};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, HighlightStyle,
    Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, StyledText, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;

use super::{
    MESSAGES_HEADING_SELECTOR, MESSAGES_NOTE_SELECTOR, NO_MATCHES_SELECTOR, SECTION_GAP,
    SESSION_ROW_GAP, Sidebar, SidebarEvent, UNOPENED_HIT_SELECTOR, hit_row_selector,
};
use crate::keyboard::{ActivateItem, FILTER_KEYS_LABEL, MESSAGE_HIT_CONTEXT};
use crate::theme;
use crate::theme::app_colours::search_hit_colour;
use crate::theme::type_scale::{BASE_LINE_HEIGHT, SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT};

/// How long the query rests after the last keystroke before the messages are searched.
const SEARCH_DELAY: Duration = Duration::from_millis(150);
/// The fewest characters of the trimmed query that search the messages.
const MIN_QUERY_CHARS: usize = 3;
const NO_MATCHES: &str = "No matches";

const ROW_PADDING: Pixels = px(8.);
const ICON_GAP: Pixels = px(10.);
const ICON_SIZE: Pixels = px(16.);
const TITLE_SNIPPET_GAP: Pixels = px(1.);
const NAME_AGE_GAP: Pixels = px(6.);
/// How faint the hits of a query the field has left are drawn until the new answer.
const STALE_OPACITY: f32 = 0.5;

/// What the Messages group shows for the query.
pub(crate) enum MessageResults {
    /// The trimmed query is shorter than [`MIN_QUERY_CHARS`], so only the hint shows. It stays
    /// so until the first search past that length answers.
    BelowMinimum,
    /// The search failed and a toast said why.
    NotShown,
    /// The hits, best first, at most [`DEFAULT_MAX_HITS`], each with its author.
    Hits(Vec<AuthoredHit>),
    /// The query cannot be searched, for the reason given, which shows in place of the group.
    Invalid(String),
}

/// Why the hit chosen last did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnopenedHit {
    SessionGone,
    MessageGone,
    /// The hit is off the Branch shown while its reply generates, which may not move.
    ReplyGenerating,
    /// The hit is off the Branch shown while an edit is open, which the move would drop.
    EditOpen,
}

impl UnopenedHit {
    /// Each fits one line of the sidebar at its default width, which is all the slot has.
    fn line(self) -> &'static str {
        match self {
            Self::SessionGone => "That session no longer exists",
            Self::MessageGone => "That message no longer exists",
            Self::ReplyGenerating => "Wait for the reply to finish",
            Self::EditOpen => "Save or cancel the open edit first",
        }
    }
}

/// The Messages group's state within [`Sidebar`].
pub(super) struct MessageSearch {
    results: MessageResults,
    /// Why the hit chosen last did not open; said until the next results replace the group or a
    /// hit chosen since is revealed.
    unopened: Option<UnopenedHit>,
    /// The trimmed query the results are for or are being searched for.
    query: String,
    /// The trimmed query the shown results were searched for, which differs from `query` while a
    /// search for the field's new query has not answered.
    results_query: String,
    /// The focus of each hit row, by position.
    hit_focus: Vec<FocusHandle>,
    /// Asks for the search once the query has rested; replacing it drops the request before it.
    _waiting: Option<Task<()>>,
}

impl MessageSearch {
    pub(super) fn new() -> Self {
        Self {
            results: MessageResults::BelowMinimum,
            unopened: None,
            query: String::new(),
            results_query: String::new(),
            hit_focus: Vec::new(),
            _waiting: None,
        }
    }

    pub(super) fn hits(&self) -> &[AuthoredHit] {
        match &self.results {
            MessageResults::Hits(hits) => hits,
            _ => &[],
        }
    }

    /// Each shown hit with the focus of its row.
    fn shown_hits(&self) -> impl Iterator<Item = (&AuthoredHit, &FocusHandle)> {
        self.hits().iter().zip(&self.hit_focus)
    }
}

/// A muted line of the Messages group's head: the heading, or a line in its place.
struct HeadLine {
    selector: &'static str,
    text: String,
    is_heading: bool,
}

/// One line of plain text with the byte ranges set in bold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetLine {
    pub text: String,
    pub bold: Vec<Range<usize>>,
}

/// The colours a hit row's snippet is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnippetColours {
    /// The text of the snippet outside its matched pieces.
    pub text: Hsla,
    /// The text of the matched pieces.
    pub matched_text: Hsla,
    /// What the matched pieces are drawn on, the theme's `adamantine.search_hit`.
    pub matched_background: Hsla,
}

/// The colours a hit row's snippet is drawn in under the installed theme.
pub fn snippet_colours(cx: &App) -> SnippetColours {
    SnippetColours {
        text: cx.theme().muted_foreground,
        matched_text: cx.theme().foreground,
        matched_background: search_hit_colour(cx),
    }
}

/// What a hit row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitRow {
    pub session: String,
    /// How long ago the message was sent, in the session rows' format.
    pub age: String,
    /// The message's author, then its snippet, as a session row shows its last message.
    pub snippet: SnippetLine,
    /// What a screen reader announces for the row: `"<author> in <session>, <age>: <snippet>"`.
    pub label: String,
}

/// `segments` as one line of plain text: each run of line breaks and other whitespace controls
/// becomes one space, every other control character is dropped, and the matched segments are
/// bold. The text is never read as Markdown and no display rule applies, because the highlight
/// positions belong to the stored text.
fn snippet_line(segments: &[HighlightSegment]) -> SnippetLine {
    let mut line = SnippetLine {
        text: String::new(),
        bold: Vec::new(),
    };
    let mut after_fold = false;
    for segment in segments {
        let start = line.text.len();
        for c in segment.text.chars() {
            match plain_char(c) {
                Shown::As(c) => {
                    line.text.push(c);
                    after_fold = false;
                }
                Shown::Folded if !after_fold => {
                    line.text.push(' ');
                    after_fold = true;
                }
                Shown::Folded | Shown::Dropped => {}
            }
        }
        if segment.matched && line.text.len() > start {
            line.bold.push(start..line.text.len());
        }
    }
    line
}

/// How a character of a stored message shows in a one-line snippet.
enum Shown {
    As(char),
    /// A line break or other whitespace control, which a run of shows as one space.
    Folded,
    Dropped,
}

fn plain_char(c: char) -> Shown {
    let separator = matches!(c, '\u{2028}' | '\u{2029}');
    if separator || (c.is_control() && c.is_whitespace()) {
        Shown::Folded
    } else if c.is_control() {
        Shown::Dropped
    } else {
        Shown::As(c)
    }
}

/// `line` after "`author`: ", the bold ranges moved with the text.
fn said_by(author: &str, line: SnippetLine) -> SnippetLine {
    let text = format!("{author}: {}", line.text);
    let shift = text.len() - line.text.len();
    SnippetLine {
        text,
        bold: line
            .bold
            .into_iter()
            .map(|range| range.start + shift..range.end + shift)
            .collect(),
    }
}

fn hit_row(authored: &AuthoredHit) -> HitRow {
    let hit = &authored.hit;
    let session = hit.session_name.clone();
    let age = age_label_since(SystemTime::from(hit.timestamp));
    let snippet = snippet_line(&hit.snippet);
    let label = format!("{} in {session}, {age}: {}", authored.author, snippet.text);
    HitRow {
        session,
        age,
        snippet: said_by(&authored.author, snippet),
        label,
    }
}

impl Sidebar {
    /// Starts over the Messages group for the query now in the field: the hint below
    /// [`MIN_QUERY_CHARS`], otherwise a search asked for once the query has rested.
    pub(super) fn messages_follow_query(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim().to_owned();
        let search = &mut self.messages;
        if query.chars().count() < MIN_QUERY_CHARS {
            search.results = MessageResults::BelowMinimum;
            search.unopened = None;
            search.hit_focus.clear();
            search.query.clear();
            search.results_query.clear();
            search._waiting = None;
            return;
        }
        search.query.clone_from(&query);
        search._waiting = Some(cx.spawn(async move |sidebar, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            // A sidebar that is gone has no group left to fill.
            sidebar
                .update(cx, |_, cx| cx.emit(SidebarEvent::SearchMessages(query)))
                .ok();
        }));
    }

    /// The trimmed query the Messages group shows hits for or is being searched for, or `None`
    /// below [`MIN_QUERY_CHARS`].
    pub(crate) fn message_query(&self) -> Option<&str> {
        Some(self.messages.query.as_str()).filter(|query| !query.is_empty())
    }

    /// Shows `results` of searching the messages for `query`, unless the field has moved on to
    /// another query since. A focused hit row that goes away hands the keyboard to the field.
    pub(crate) fn show_message_results(
        &mut self,
        query: &str,
        results: MessageResults,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.messages.query != query {
            return;
        }
        self.messages.results = results;
        self.messages.results_query = query.to_owned();
        self.messages.unopened = None;
        let count = self.messages.hits().len();
        let focused_row_goes = self
            .messages
            .hit_focus
            .iter()
            .skip(count)
            .any(|focus| focus.is_focused(window));
        self.messages
            .hit_focus
            .resize_with(count, || cx.focus_handle());
        if focused_row_goes {
            self.focus_search(window, cx);
        }
        cx.notify();
    }

    /// Shows `results` of searching the messages again for `query` after the hit chosen was
    /// gone, with the line saying what was gone, unless the field has moved on to another query.
    pub(crate) fn show_stale_hit(
        &mut self,
        gone: UnopenedHit,
        query: &str,
        results: MessageResults,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_message_results(query, results, window, cx);
        if self.messages.query == query {
            self.messages.unopened = Some(gone);
        }
    }

    /// Says why the hit chosen last did not open, with the results as they are.
    pub(crate) fn say_hit_unopened(&mut self, unopened: UnopenedHit, cx: &mut Context<Self>) {
        self.messages.unopened = Some(unopened);
        cx.notify();
    }

    /// Drops the line saying why a hit did not open, once a hit chosen since has been revealed.
    pub(crate) fn hit_opened(&mut self, cx: &mut Context<Self>) {
        self.messages.unopened = None;
        cx.notify();
    }

    /// The line saying why the hit chosen last did not open, until the next results replace the
    /// group or a hit chosen since is revealed.
    pub fn unopened_hit_line(&self) -> Option<&'static str> {
        self.messages.unopened.map(UnopenedHit::line)
    }

    /// The heading of the Messages group, "Messages (N)" or "Messages (200+)" at the cap, or
    /// `None` when the group is left out.
    pub fn messages_heading(&self) -> Option<String> {
        let count = self.messages.hits().len();
        match count {
            0 => None,
            DEFAULT_MAX_HITS.. => Some(format!("Messages ({DEFAULT_MAX_HITS}+)")),
            _ => Some(format!("Messages ({count})")),
        }
    }

    /// The muted line where the Messages group would be: the hint below three characters, or
    /// why the query cannot be searched.
    pub fn messages_note(&self) -> Option<String> {
        if self.query.is_empty() {
            return None;
        }
        match &self.messages.results {
            MessageResults::BelowMinimum => Some(format!(
                "Messages search from {MIN_QUERY_CHARS} characters · {FILTER_KEYS_LABEL}"
            )),
            MessageResults::Invalid(reason) => Some(reason.clone()),
            MessageResults::NotShown | MessageResults::Hits(_) => None,
        }
    }

    /// Whether the search found neither a session nor a message.
    pub fn shows_no_matches(&self) -> bool {
        let messages_found_nothing = match &self.messages.results {
            MessageResults::BelowMinimum => true,
            MessageResults::Hits(hits) => hits.is_empty(),
            MessageResults::NotShown | MessageResults::Invalid(_) => false,
        };
        !self.query.is_empty() && messages_found_nothing && self.shown_sessions().next().is_none()
    }

    /// What hit row `index` shows, if there is one.
    pub fn hit_row(&self, index: usize) -> Option<HitRow> {
        self.messages.hits().get(index).map(hit_row)
    }

    /// The muted lines the Messages group's head shows above [`Self::unopened_slot`], in order.
    fn head_lines(&self) -> Vec<HeadLine> {
        let no_matches = self.shows_no_matches().then(|| HeadLine {
            selector: NO_MATCHES_SELECTOR,
            text: NO_MATCHES.to_owned(),
            is_heading: false,
        });
        let note = self.messages_note().map(|text| HeadLine {
            selector: MESSAGES_NOTE_SELECTOR,
            text,
            is_heading: false,
        });
        let heading = self.messages_heading().map(|text| HeadLine {
            selector: MESSAGES_HEADING_SELECTOR,
            text,
            is_heading: true,
        });
        [no_matches, note, heading].into_iter().flatten().collect()
    }

    /// The line under the heading saying why the hit chosen last did not open. It stands there
    /// blank while hits show, so that saying so moves no row. Text wider than the sidebar is cut
    /// off, never wrapped.
    fn unopened_slot(&self, cx: &App) -> Option<Stateful<Div>> {
        let line = self.unopened_hit_line();
        (line.is_some() || !self.messages.hits().is_empty()).then(|| {
            div()
                .id("unopened-hit-slot")
                .h(SUPPORTING_LINE_HEIGHT)
                .line_height(SUPPORTING_LINE_HEIGHT)
                .truncate()
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().muted_foreground)
                .when_some(line, |slot, line| {
                    slot.debug_selector(|| UNOPENED_HIT_SELECTOR.to_owned())
                        .role(gpui::Role::Status)
                        .aria_label(line)
                        .child(line)
                })
        })
    }

    /// Whether the results shown are of a query the field has left, its search not yet answered.
    fn results_are_stale(&self) -> bool {
        self.messages.results_query != self.messages.query
    }

    /// The focus of each drawn hit row with its position among the list's children, the
    /// Messages group starting at child `first_child`. Stale rows are no stops, so the keyboard
    /// cannot open a hit of a query no longer typed.
    pub(super) fn hit_stops(&self, first_child: usize) -> Vec<(FocusHandle, usize)> {
        if self.results_are_stale() {
            return Vec::new();
        }
        // Hits always have their heading above them, so the head is one list child.
        let first_hit = first_child + 1;
        self.messages
            .shown_hits()
            .enumerate()
            .map(|(index, (_, focus))| (focus.clone(), first_hit + index))
            .collect()
    }

    /// The list children of the Messages group: its head, which is the heading or the lines
    /// standing in for it, then the hit rows.
    pub(super) fn message_group(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let lines: Vec<_> = self
            .head_lines()
            .into_iter()
            .map(|line| {
                let selector = line.selector;
                div()
                    .debug_selector(move || selector.to_owned())
                    .text_size(SECONDARY_SIZE)
                    .text_color(muted)
                    .when(line.is_heading, |line| line.font_semibold())
                    .child(line.text)
            })
            .collect();
        let slot = self.unopened_slot(cx);
        let follows_sessions = self.shown_sessions().next().is_some();
        let head = (!lines.is_empty() || slot.is_some()).then(|| {
            v_flex()
                .flex_shrink_0()
                .when(follows_sessions, |head| {
                    head.pt(SECTION_GAP - SESSION_ROW_GAP)
                })
                .pb(SECTION_GAP - SESSION_ROW_GAP)
                .children(lines)
                .children(slot)
                .into_any_element()
        });
        let rows: Vec<_> = self
            .messages
            .shown_hits()
            .enumerate()
            .map(|(index, (hit, focus))| self.render_hit(index, hit, focus, cx))
            .collect();
        head.into_iter().chain(rows).collect()
    }

    fn render_hit(
        &self,
        index: usize,
        hit: &AuthoredHit,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = hit_row(hit);
        let session_id = hit.hit.session_id.clone();
        let message_id = hit.hit.message_id;
        let first_match = hit.hit.first_match_offset();
        let open = move |sidebar: &mut Sidebar, cx: &mut Context<Sidebar>| {
            cx.emit(SidebarEvent::OpenMessage {
                session_id: session_id.clone(),
                message_id,
                first_match,
            });
            sidebar.error = None;
        };
        let on_key = open.clone();
        let colours = snippet_colours(cx);
        let matched = HighlightStyle {
            color: Some(colours.matched_text),
            font_weight: Some(FontWeight::BOLD),
            background_color: Some(colours.matched_background),
            ..HighlightStyle::default()
        };
        let snippet = StyledText::new(row.snippet.text.clone()).with_highlights(
            row.snippet
                .bold
                .iter()
                .map(|range| (range.clone(), matched)),
        );
        let element_id: ElementId = SharedString::from(format!("message-hit-{index}")).into();
        let element = div()
            .id(element_id)
            .debug_selector(|| hit_row_selector(index))
            .role(gpui::Role::ListItem)
            .aria_label(row.label);
        let element = if self.results_are_stale() {
            element
                .opacity(STALE_OPACITY)
                // Without this the click would take the keyboard out of the search field.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        } else {
            let hovered = cx.theme().sidebar_accent;
            element
                .key_context(MESSAGE_HIT_CONTEXT)
                .track_focus(focus)
                .on_action(cx.listener(move |sidebar, _: &ActivateItem, _, cx| {
                    on_key(sidebar, cx);
                }))
                .on_click({
                    let focus = focus.clone();
                    cx.listener(move |sidebar, _: &ClickEvent, window, cx| {
                        window.focus(&focus, cx);
                        open(sidebar, cx);
                    })
                })
                .cursor_pointer()
                .hover(move |row| row.bg(hovered))
        };
        element
            .w_full()
            .flex()
            .items_start()
            .gap(ICON_GAP)
            .flex_shrink_0()
            .p(ROW_PADDING - theme::FOCUS_RING_WIDTH)
            .rounded(cx.theme().radius)
            .map(|element| theme::focus_ring(element, false, cx))
            .focus_visible(|style| theme::focus_ring(style, true, cx))
            .child(
                div().h(BASE_LINE_HEIGHT).flex().items_center().child(
                    Icon::new(ExtraIcon::MessageSquare)
                        .with_size(ICON_SIZE)
                        .text_color(cx.theme().muted_foreground),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(TITLE_SNIPPET_GAP)
                    .child(
                        h_flex()
                            .gap(NAME_AGE_GAP)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_base()
                                    .font_medium()
                                    .line_height(BASE_LINE_HEIGHT)
                                    .text_color(cx.theme().foreground)
                                    .child(row.session),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_size(SECONDARY_SIZE)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(row.age),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(SECONDARY_SIZE)
                            .text_color(colours.text)
                            .child(snippet),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(text: &str, matched: bool) -> HighlightSegment {
        HighlightSegment {
            text: text.to_owned(),
            matched,
        }
    }

    #[test]
    fn a_snippet_folds_line_breaks_drops_controls_and_bolds_what_matched() {
        let line = snippet_line(&[
            segment("first\r\nsecond\t", false),
            segment("li\u{1b}[1mght", true),
            segment("\u{2028}end\u{7}", false),
        ]);

        assert_eq!(line.text, "first second li[1mght end");
        assert_eq!(&line.text[line.bold[0].clone()], "li[1mght");
        assert_eq!(line.bold.len(), 1);
    }

    #[test]
    fn a_matched_segment_of_controls_only_bolds_nothing() {
        let line = snippet_line(&[segment("a ", false), segment("\u{1}", true)]);

        assert_eq!(line.text, "a ");
        assert!(line.bold.is_empty());
    }
}
