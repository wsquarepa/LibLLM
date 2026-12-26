//! The Messages group of the sidebar's search: the hint below three characters, the full-text
//! hits under the Sessions group with their rows, the inline query error, "No matches" and why a
//! chosen hit did not open, in place of the group's heading.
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
    SharedString, StatefulInteractiveElement as _, Styled, StyledText, Task, TextOverflow, Window,
    div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as ExtraIcon;

use super::{
    MESSAGES_HEADING_SELECTOR, MESSAGES_NOTE_SELECTOR, NO_MATCHES_SELECTOR, SECTION_GAP,
    SESSION_ROW_GAP, Sidebar, SidebarEvent, UNOPENED_HIT_SELECTOR, hit_row_selector,
};
use crate::keyboard::{ActivateItem, MESSAGE_HIT_CONTEXT};
use crate::theme;
use crate::theme::app_colours::search_hit_colour;
use crate::theme::type_scale::{BASE_LINE_HEIGHT, SECONDARY_SIZE};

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
/// Stands between the author and the message's text, as part of the author's share of the line.
const AUTHOR_TEXT_GAP: Pixels = px(4.);
/// The share of a hit's second line its author may take.
const AUTHOR_SHARE: f32 = 0.3;
/// What ends an author cut short, keeping the colon that says who it names.
const CUT_AUTHOR_END: &str = "…:";
/// The share of a hit's second line the text before the first match may take.
const LEAD_SHARE: f32 = 0.25;
/// How much more readily than the match the text before it gives up its width. Large enough that
/// the match's part is lost in rounding, because losing a fraction of a pixel can cut it.
const LEAD_SHRINK: f32 = 1e9;
/// The most characters of a message laid out before its first match, and from the match on. Text
/// that long is wider than the widest sidebar, so where a message is cut here, the line cuts it
/// again and marks the cut.
const LAID_OUT_CHARS: usize = 256;
/// What stands for the text cut off before the first match.
const CUT_START: &str = "…";
/// How faint the hits of a query the field has left are drawn until the new answer.
const STALE_OPACITY: f32 = 0.5;

/// What a search for the trimmed query answered.
pub(crate) enum MessageResults {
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
    /// Each fits one line of the sidebar at its smallest width, which is all the heading has.
    fn line(self) -> &'static str {
        match self {
            Self::SessionGone => "Session no longer exists",
            Self::MessageGone => "Message no longer exists",
            Self::ReplyGenerating => "Wait for the reply to finish",
            Self::EditOpen => "Save or cancel the edit first",
        }
    }
}

/// The Messages group's state within [`Sidebar`].
pub(super) struct MessageSearch {
    /// The last answer with the trimmed query it was searched for, which differs from the
    /// field's while a search for its new query has not answered. `None` while the trimmed query
    /// is shorter than [`MIN_QUERY_CHARS`], and past that length until the first search answers.
    results: Option<(String, MessageResults)>,
    /// Why the hit chosen last did not open; said until the next results replace the group or a
    /// hit chosen since is revealed.
    unopened: Option<UnopenedHit>,
    /// The focus of each hit row, by position.
    hit_focus: Vec<FocusHandle>,
    /// Asks for the search once the query has rested; replacing it drops the request before it.
    _waiting: Option<Task<()>>,
}

impl MessageSearch {
    pub(super) fn new() -> Self {
        Self {
            results: None,
            unopened: None,
            hit_focus: Vec::new(),
            _waiting: None,
        }
    }

    pub(super) fn hits(&self) -> &[AuthoredHit] {
        match &self.results {
            Some((_, MessageResults::Hits(hits))) => hits,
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
    kind: HeadLineKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeadLineKind {
    Heading,
    /// Stands in the heading's own line, so it is cut off, never wrapped.
    Unopened,
    Note,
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
    /// Who wrote the message, as its header names them.
    pub author: String,
    /// The stored text around its first match.
    pub snippet: SnippetLine,
    /// What a screen reader announces for the row: `"<author> in <session>, <age>: <text>"`, the
    /// text being the few words around the best match.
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

/// The part of a message to lay out: [`LAID_OUT_CHARS`] characters before its first match and as
/// many from there on, or from its start where nothing matched.
fn around_first_match(message: &[HighlightSegment]) -> Vec<HighlightSegment> {
    let first = message
        .iter()
        .position(|segment| segment.matched)
        .unwrap_or(0);
    let (before, rest) = message.split_at(first);
    let mut part: Vec<_> = before
        .last()
        .map(|HighlightSegment { text, matched }| {
            let start = text
                .char_indices()
                .rev()
                .nth(LAID_OUT_CHARS - 1)
                .map_or(0, |(at, _)| at);
            HighlightSegment {
                text: text[start..].to_owned(),
                matched: *matched,
            }
        })
        .into_iter()
        .collect();
    let mut room = LAID_OUT_CHARS;
    for segment in rest {
        if room == 0 {
            break;
        }
        let text: String = segment.text.chars().take(room).collect();
        room -= text.chars().count();
        part.push(HighlightSegment {
            text,
            matched: segment.matched,
        });
    }
    part
}

fn hit_row(authored: &AuthoredHit) -> HitRow {
    let hit = &authored.hit;
    let session = hit.session_name.clone();
    let age = age_label_since(SystemTime::from(hit.timestamp));
    let summary = snippet_line(&hit.snippet).text;
    let label = format!("{} in {session}, {age}: {summary}", authored.author);
    HitRow {
        session,
        age,
        author: authored.author.clone(),
        snippet: snippet_line(&around_first_match(&hit.full_text)),
        label,
    }
}

/// The second line of hit row `index`: who wrote the message, then its text.
pub fn hit_line_selector(index: usize) -> String {
    format!("sidebar-message-hit-line-{index}")
}

/// A hit row's second line, never wrapped: its author, at most [`AUTHOR_SHARE`] of the line, then
/// `snippet` around its first match. The text before the match, at most [`LEAD_SHARE`] of the
/// line, loses its start and gives way first; the match is cut only when it alone does not fit
/// beside the author; the text after it takes the rest.
fn hit_line(index: usize, author: &str, snippet: &SnippetLine, colours: SnippetColours) -> Div {
    let SnippetLine { text, bold } = snippet;
    let first = bold.first().cloned().unwrap_or(0..0);
    let matched = HighlightStyle {
        color: Some(colours.matched_text),
        font_weight: Some(FontWeight::BOLD),
        background_color: Some(colours.matched_background),
        ..HighlightStyle::default()
    };
    let later = bold
        .iter()
        .skip(1)
        .map(|range| (range.start - first.end..range.end - first.end, matched));
    let rest = StyledText::new(text[first.end..].to_owned()).with_highlights(later);
    h_flex()
        .debug_selector(move || hit_line_selector(index))
        .text_size(SECONDARY_SIZE)
        .text_color(colours.text)
        .whitespace_nowrap()
        .child(
            div()
                .flex_shrink_0()
                .max_w(relative(AUTHOR_SHARE))
                .pr(AUTHOR_TEXT_GAP)
                .overflow_hidden()
                .text_overflow(TextOverflow::Truncate(CUT_AUTHOR_END.into()))
                .child(format!("{author}:")),
        )
        .child(
            div()
                .flex_shrink(LEAD_SHRINK)
                .min_w_0()
                .max_w(relative(LEAD_SHARE))
                .overflow_hidden()
                .text_overflow(TextOverflow::TruncateStart(CUT_START.into()))
                // What a cut leaves of the width stands before the text, not before the match.
                .text_right()
                .child(text[..first.start].to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::BOLD)
                .text_color(colours.matched_text)
                .bg(colours.matched_background)
                .child(text[first].to_owned()),
        )
        .child(div().flex_1().min_w_0().truncate().child(rest))
}

impl Sidebar {
    /// Starts over the Messages group for the query now in the field: the hint below
    /// [`MIN_QUERY_CHARS`], otherwise a search asked for once the query has rested.
    pub(super) fn messages_follow_query(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.message_query().map(str::to_owned) else {
            let search = &mut self.messages;
            search.results = None;
            search.unopened = None;
            search.hit_focus.clear();
            search._waiting = None;
            return;
        };
        self.messages._waiting = Some(cx.spawn(async move |sidebar, cx| {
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
        let query = self.query.trim();
        (query.chars().count() >= MIN_QUERY_CHARS).then_some(query)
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
        if self.message_query() != Some(query) {
            return;
        }
        self.messages.results = Some((query.to_owned(), results));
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
        if self.message_query() == Some(query) {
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

    /// Drops the line asking to end the edit first, once none is open.
    pub(crate) fn edit_ended(&mut self, cx: &mut Context<Self>) {
        if self.messages.unopened == Some(UnopenedHit::EditOpen) {
            self.messages.unopened = None;
            cx.notify();
        }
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
    /// why the query cannot be searched. Nothing while a search has not answered.
    pub fn messages_note(&self) -> Option<String> {
        if self.query.is_empty() {
            return None;
        }
        if self.message_query().is_none() {
            return Some(format!(
                "Type {MIN_QUERY_CHARS} or more characters to search messages"
            ));
        }
        match self.answered_results()? {
            MessageResults::Invalid(reason) => Some(reason.clone()),
            MessageResults::NotShown | MessageResults::Hits(_) => None,
        }
    }

    /// Whether the search for the query in the field found neither a session nor a message.
    pub fn shows_no_matches(&self) -> bool {
        let no_message = matches!(
            self.answered_results(),
            Some(MessageResults::Hits(hits)) if hits.is_empty()
        );
        no_message && self.shown_sessions().next().is_none()
    }

    /// The results of the query now in the field, once its search has answered.
    fn answered_results(&self) -> Option<&MessageResults> {
        let (query, results) = self.messages.results.as_ref()?;
        (Some(query.as_str()) == self.message_query()).then_some(results)
    }

    /// What hit row `index` shows, if there is one.
    pub fn hit_row(&self, index: usize) -> Option<HitRow> {
        self.messages.hits().get(index).map(hit_row)
    }

    /// The muted lines the Messages group's head shows, in order.
    fn head_lines(&self) -> Vec<HeadLine> {
        let no_matches = self.shows_no_matches().then(|| HeadLine {
            selector: NO_MATCHES_SELECTOR,
            text: NO_MATCHES.to_owned(),
            kind: HeadLineKind::Note,
        });
        let note = self.messages_note().map(|text| HeadLine {
            selector: MESSAGES_NOTE_SELECTOR,
            text,
            kind: HeadLineKind::Note,
        });
        let unopened = self.unopened_hit_line().map(|text| HeadLine {
            selector: UNOPENED_HIT_SELECTOR,
            text: text.to_owned(),
            kind: HeadLineKind::Unopened,
        });
        let heading = unopened.or_else(|| {
            self.messages_heading().map(|text| HeadLine {
                selector: MESSAGES_HEADING_SELECTOR,
                text,
                kind: HeadLineKind::Heading,
            })
        });
        [no_matches, note, heading].into_iter().flatten().collect()
    }

    /// Whether the results shown are of a query the field has left, its search not yet answered.
    fn results_are_stale(&self) -> bool {
        let answered = self
            .messages
            .results
            .as_ref()
            .map(|(query, _)| query.as_str());
        answered != self.message_query()
    }

    /// The focus of each drawn hit row with its position among the list's children, the
    /// Messages group starting at child `first_child`. Stale rows are no stops, so the keyboard
    /// cannot open a hit of a query no longer typed.
    pub(super) fn hit_stops(&self, first_child: usize) -> Vec<(FocusHandle, usize)> {
        if self.results_are_stale() {
            return Vec::new();
        }
        // Hits always have a line above them, so the head is one list child.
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
                    .id(selector)
                    .debug_selector(move || selector.to_owned())
                    .text_size(SECONDARY_SIZE)
                    .text_color(muted)
                    .map(|shown| match line.kind {
                        HeadLineKind::Heading => shown.font_semibold(),
                        HeadLineKind::Unopened => shown
                            .truncate()
                            .role(gpui::Role::Status)
                            .aria_label(line.text.clone()),
                        HeadLineKind::Note => shown,
                    })
                    .child(line.text)
            })
            .collect();
        let follows_sessions = self.shown_sessions().next().is_some();
        let head = (!lines.is_empty()).then(|| {
            v_flex()
                .flex_shrink_0()
                .when(follows_sessions, |head| {
                    head.pt(SECTION_GAP - SESSION_ROW_GAP)
                })
                .pb(SECTION_GAP - SESSION_ROW_GAP)
                .children(lines)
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
            cx.notify();
        };
        let on_key = open.clone();
        let colours = snippet_colours(cx);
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
            let fill = cx.theme().sidebar_accent;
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
                .map(|row| theme::selection_fill(row, false, fill))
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
                    .child(hit_line(index, &row.author, &row.snippet, colours)),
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

    /// GPUI's test platform shapes no text, so this shapes on the text system the Linux app
    /// draws with.
    #[cfg(target_os = "linux")]
    #[test]
    fn why_a_hit_did_not_open_fits_the_narrowest_sidebar() {
        use std::sync::Arc;

        let platform_text =
            gpui_renderer_wgpu::CosmicTextSystem::new_without_system_fonts("Noto Sans");
        let mut cx = gpui::HeadlessAppContext::new(Arc::new(platform_text));
        cx.update(|cx| crate::startup::init(cx).expect("GUI initialises"));
        let text_system = gpui::WindowTextSystem::new(Arc::clone(cx.text_system()));
        let room = px(crate::panes::SIDEBAR_MIN_WIDTH) - 2. * super::super::SIDEBAR_PADDING;

        for unopened in [
            UnopenedHit::SessionGone,
            UnopenedHit::MessageGone,
            UnopenedHit::ReplyGenerating,
            UnopenedHit::EditOpen,
        ] {
            let line = unopened.line();
            let run = gpui::TextRun {
                len: line.len(),
                font: gpui::font("Noto Sans"),
                ..Default::default()
            };
            let width = text_system
                .shape_line(line.into(), SECONDARY_SIZE, &[run], None)
                .width;
            assert!(width <= room, "{line:?} is {width} wide in {room}");
        }
    }

    /// The widths a hit's second line has at the sidebar's narrowest and at its first width, on
    /// the fonts the Linux app draws with.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_found_word_is_drawn_whole_in_the_apps_own_font() {
        use std::sync::Arc;

        const LEADS: [&str; 4] = [
            "",
            "the glowing ",
            "WWWWWWWW ",
            "of WWWWWWWWWWWWWWWWWWWWWWWW",
        ];
        const AUTHORS: [&str; 2] = ["You", "Aurelia Vanterpool of the Northern Light"];

        struct Lines(Pixels);

        impl gpui::Render for Lines {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let lines = AUTHORS.iter().flat_map(|author| {
                    LEADS.map(|lead| {
                        let snippet = snippet_line(&[
                            segment(lead, false),
                            segment("beacon", true),
                            segment(" shines over the bay", false),
                        ]);
                        hit_line(0, author, &snippet, snippet_colours(cx))
                    })
                });
                v_flex().w(self.0).children(lines.collect::<Vec<_>>())
            }
        }

        let platform_text =
            gpui_renderer_wgpu::CosmicTextSystem::new_without_system_fonts("Noto Sans");
        let mut cx = gpui::HeadlessAppContext::new(Arc::new(platform_text));
        cx.update(|cx| crate::startup::init(cx).expect("GUI initialises"));
        for width in [px(126.), px(186.)] {
            let window = cx
                .open_window(gpui::size(px(500.), px(400.)), |_, cx| {
                    gpui::AppContext::new(cx, |_| Lines(width))
                })
                .expect("a window opens");
            cx.run_until_parked();
            let (word, drawn) = window
                .update(&mut cx, |_, window, cx| {
                    let run = gpui::TextRun {
                        len: "beacon".len(),
                        font: window.text_style().font().bold(),
                        ..Default::default()
                    };
                    let word = window
                        .text_system()
                        .shape_line("beacon".into(), SECONDARY_SIZE, &[run], None)
                        .width;
                    let matched = gpui::Background::from(snippet_colours(cx).matched_background);
                    let drawn: Vec<_> = window
                        .painted_quads()
                        .into_iter()
                        .filter(|quad| quad.background == matched)
                        .map(|quad| quad.bounds.intersect(&quad.content_mask.bounds).size.width)
                        .collect();
                    (word.scale(window.scale_factor()).floor(), drawn)
                })
                .expect("the window is open");
            assert_eq!(drawn.len(), AUTHORS.len() * LEADS.len());
            assert!(
                drawn.iter().all(|seen| *seen >= word),
                "{drawn:?} of {word:?}"
            );
        }
    }

    #[test]
    fn only_the_text_near_the_first_match_of_a_long_message_is_laid_out() {
        let far = "\u{e9} ".repeat(5000);
        let part = around_first_match(&[
            segment(&far, false),
            segment("beacon", true),
            segment(" and ", false),
            segment("beacon", true),
            segment(&far, false),
        ]);

        let shown: Vec<_> = part
            .iter()
            .map(|segment| (segment.text.chars().count(), segment.matched))
            .collect();
        assert_eq!(
            shown,
            [(256, false), (6, true), (5, false), (6, true), (239, false)]
        );
        assert!(far.ends_with(&part[0].text));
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
