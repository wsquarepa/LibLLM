//! Read-only Markdown shared by the chat, Library, and new-chat wizard.

use std::ops::{Range, RangeInclusive};
use std::panic::catch_unwind;
use std::sync::LazyLock;

use gpui::{App, Context, Entity, Window};
use gpui_component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, TextViewStyle, markdown_ast::Node,
};
use markdown::{ParseOptions, to_mdast};

use crate::code_block_header::{CodeBlockHeader, below_the_header};
use crate::line_breaks::keep_line_breaks;
use crate::links::open_link;
use crate::theme;

// The leading element decides whether the block stays with gpui-base 1.1's HTML renderer.
// Ceiling: elements nested inside such a block are not checked against this list, so an
// unsupported one follows that renderer's rules and is not shown literally. A toolkit fallback
// that draws unsupported elements within HTML blocks as written would remove the limit.
const NATIVE_HTML_BLOCK_ELEMENTS: &[&str] = &[
    "a",
    "address",
    "article",
    "aside",
    "b",
    "blockquote",
    "body",
    "br",
    "code",
    "del",
    "details",
    "dialog",
    "div",
    "dl",
    "em",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "i",
    "img",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "s",
    "section",
    "strong",
    "summary",
    "table",
    "u",
    "ul",
];

/// The inline elements gpui-base 1.1 draws as formatting when their tags pair up.
const TOOLKIT_INLINE_MARKS: &[&str] =
    &["b", "del", "em", "i", "mark", "s", "strike", "strong", "u"];

/// An inline tag as gpui-base 1.1 reads it to pair formatting marks: whether it closes, and its
/// name, lowercased.
struct ToolkitTag {
    closing: bool,
    name: String,
}

static EXTENSIONS: LazyLock<MarkdownExtensions> = LazyLock::new(|| {
    MarkdownExtensions::default()
        .plugin(LiteralInlineHtml)
        .block_parser(literal_html_block)
});

/// A text for [`read_only_markdown`], which tells where it drew what.
pub(crate) fn markdown_state(markdown: &str, cx: &mut Context<TextViewState>) -> TextViewState {
    TextViewState::markdown(markdown, cx).hit_testable(true)
}

/// Draws `state`, a [`markdown_state`] whose text [`prepare`] made, as read-only Markdown, with
/// `header` over each fenced code block.
pub(crate) fn read_only_markdown(
    state: &Entity<TextViewState>,
    header: CodeBlockHeader,
    window: &Window,
    cx: &App,
) -> TextView {
    // The toolkit draws indented code and display math as code blocks too. Their spans index the
    // source of the parse being drawn, which can trail the text the owner holds.
    let drawn = state.read(cx).rendered_text();
    let view = TextView::new(state)
        .markdown_extensions(EXTENSIONS.clone())
        .style(TextViewStyle::default().code_block(below_the_header()))
        .code_block_actions(move |block, window, cx| {
            header.render(
                block
                    .span
                    .map(|span| span.start)
                    .filter(|&start| is_fenced_code_at(drawn.source(), start)),
                block.lang(),
                block.code(),
                window,
                cx,
            )
        });
    theme::focus_ring(
        view,
        window.last_input_was_keyboard() && state.read(cx).focus_handle().is_focused(window),
        cx,
    )
    .on_link_click(open_link)
}

/// A code block of rendered markdown, as the toolkit draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CodeBlockSource {
    /// Where the block starts in the markdown.
    pub(crate) start: usize,
    /// The language on its fence, as written.
    pub(crate) lang: Option<String>,
    /// The code between its fences, without the indentation of a list item or block quote it
    /// is in.
    pub(crate) code: String,
}

/// The fenced code blocks of `markdown`, in order. Empty for markdown that cannot be parsed.
pub(crate) fn code_blocks(markdown: &str) -> Vec<CodeBlockSource> {
    let mut blocks = Vec::new();
    if let Some(root) = parse(markdown) {
        collect_code_blocks(markdown, &root, &mut blocks);
    }
    blocks
}

fn collect_code_blocks(markdown: &str, node: &Node, blocks: &mut Vec<CodeBlockSource>) {
    match node {
        Node::Code(code) => {
            if let Some(position) = &code.position
                && is_fenced_code_at(markdown, position.start.offset)
            {
                blocks.push(CodeBlockSource {
                    start: position.start.offset,
                    lang: code.lang.clone(),
                    code: code.value.clone(),
                });
            }
        }
        _ => {
            for child in node.children().into_iter().flatten() {
                collect_code_blocks(markdown, child, blocks);
            }
        }
    }
}

/// A part of markdown that is drawn as Tab stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabStops {
    /// Where it stands in the markdown, if that is known.
    pub(crate) source: Option<Range<usize>>,
    /// How many Tab stops it may be drawn as.
    pub(crate) count: RangeInclusive<usize>,
}

/// Links of which neither the number nor the places are known.
const UNKNOWN_LINKS: TabStops = TabStops {
    source: None,
    count: 0..=usize::MAX,
};

/// What is drawn as Tab stops in rendered `markdown`, in the order it is drawn: links, and fenced
/// code blocks for their Copy buttons. Empty for markdown that cannot be parsed.
pub(crate) fn tab_stops(markdown: &str) -> Vec<TabStops> {
    let mut stops = Vec::new();
    if let Some(root) = parse(markdown) {
        collect_tab_stops(markdown, &root, None, &mut stops);
        // The footnotes are drawn after all else, each with links back to its marks.
        if holds(&root, &|node| matches!(node, Node::FootnoteDefinition(_))) {
            stops.push(UNKNOWN_LINKS);
        }
    }
    stops
}

/// Collects the Tab stops of `node`. For one within a line of text, `in_pieces` tells whether the
/// toolkit draws that text in pieces, with a Tab stop for each piece of a link: one starts at each
/// new line, and where words turn into code. In any other text a link has one for each line that it
/// has in `markdown`.
fn collect_tab_stops(
    markdown: &str,
    node: &Node,
    in_pieces: Option<bool>,
    stops: &mut Vec<TabStops>,
) {
    let count = match node {
        Node::Link(_) | Node::LinkReference(_) => {
            let least = least_pieces(node);
            let most = if in_pieces == Some(true) {
                usize::MAX
            } else {
                least
            };
            // The toolkit lets no key reach a link that is only a picture.
            (least > 0).then_some(least..=most)
        }
        Node::FootnoteReference(_) => Some(1..=1),
        Node::Code(code) => (code.position.as_ref())
            .is_some_and(|position| is_fenced_code_at(markdown, position.start.offset))
            .then_some(1..=1),
        Node::Html(html) => {
            if in_pieces.is_none() && !is_drawn_literally(&html.value) {
                stops.push(UNKNOWN_LINKS);
            }
            None
        }
        Node::FootnoteDefinition(_) => None,
        _ => {
            let in_pieces = match node {
                Node::Paragraph(_) | Node::Heading(_) | Node::TableCell(_) => {
                    Some(holds(node, &breaks_into_pieces))
                }
                _ => in_pieces,
            };
            for child in node.children().into_iter().flatten() {
                collect_tab_stops(markdown, child, in_pieces, stops);
            }
            None
        }
    };
    stops.extend(count.map(|count| {
        TabStops {
            source: node
                .position()
                .map(|position| position.start.offset..position.end.offset),
            count,
        }
    }));
}

/// Whether a text that holds `node` is drawn in pieces.
fn breaks_into_pieces(node: &Node) -> bool {
    matches!(
        node,
        Node::InlineCode(_)
            | Node::Image(_)
            | Node::ImageReference(_)
            | Node::FootnoteReference(_)
            | Node::Html(_)
    )
}

/// Whether `is_it` is true of `node` or of anything in it.
fn holds(node: &Node, is_it: &dyn Fn(&Node) -> bool) -> bool {
    is_it(node) || (node.children().into_iter().flatten()).any(|child| holds(child, is_it))
}

/// How many pieces the text of `link` is drawn in at least, which is when none of its lines is
/// wrapped.
fn least_pieces(link: &Node) -> usize {
    /// Counts on from `pieces`. `in_code` tells of the last one, unless it has ended.
    fn count(node: &Node, pieces: &mut usize, in_code: &mut Option<bool>) {
        let (text, is_code) = match node {
            Node::Text(text) => (&text.value, false),
            Node::InlineCode(code) => (&code.value, true),
            Node::Image(_) | Node::ImageReference(_) | Node::Break(_) => {
                *in_code = None;
                return;
            }
            _ => {
                for child in node.children().into_iter().flatten() {
                    count(child, pieces, in_code);
                }
                return;
            }
        };
        if !text.trim().is_empty() && *in_code != Some(is_code) {
            *pieces += 1;
            *in_code = Some(is_code);
        }
    }
    let mut pieces = 0;
    count(link, &mut pieces, &mut None);
    pieces
}

/// Whether the code block that starts at byte `start` of `markdown` is fenced, by backticks or
/// tildes. A fence's block starts at the fence, past any indentation, while indented code starts
/// with its indentation and display math with `$$`. `false` for a `start` outside `markdown`.
fn is_fenced_code_at(markdown: &str, start: usize) -> bool {
    markdown
        .get(start..)
        .is_some_and(|block| block.starts_with("```") || block.starts_with("~~~"))
}

/// Markdown that renders as `text` exactly, every ASCII punctuation character escaped so that
/// none of it is read as markup.
pub(crate) fn literal_markdown(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if ch.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// The syntax tree of `text`, read as GitHub's markdown with block math, which is what the
/// toolkit renders. `None` when the parser refuses the text or panics on it, which is logged.
pub(crate) fn parse(text: &str) -> Option<Node> {
    // Like the toolkit, contain markdown-rs panics on model and user input.
    let parsed = catch_unwind(|| {
        let mut options = ParseOptions::gfm();
        options.constructs.math_flow = true;
        to_mdast(text, &options)
    });
    match parsed {
        Ok(Ok(root)) => Some(root),
        Ok(Err(error)) => {
            tracing::warn!(failure = "parse_error", rule_id = %error.rule_id, "markdown.parse");
            None
        }
        // The payload is not logged: a slicing panic quotes the text being parsed, which is a
        // private message body. `crate::panic_hook` printed only where it was raised.
        Err(_) => {
            tracing::warn!(failure = "parser_panic", "markdown.parse");
            None
        }
    }
}

/// A message's text as the markdown renderer is handed it.
pub(crate) struct PreparedMarkdown {
    /// The text with its single newlines kept as line breaks (see [`keep_line_breaks`]).
    pub(crate) markdown: String,
    /// Whether the text has a table anywhere in it, written as markdown or as HTML, which needs
    /// the whole width of the message's column. `false` for text that cannot be parsed.
    pub(crate) has_table: bool,
}

/// Prepares `text` for the renderer from one parse of it. An inline tag that is shown as
/// written is escaped into ordinary text, which wraps in a narrow column where the toolkit would
/// shrink a kept tag to fit.
pub(crate) fn prepare(text: &str) -> PreparedMarkdown {
    let root = parse(text);
    let mut literal = Vec::new();
    if let Some(root) = &root {
        collect_literal_inline_html(root, &mut literal);
    }
    PreparedMarkdown {
        markdown: keep_line_breaks(text, root.as_ref(), &literal).into_owned(),
        has_table: root.as_ref().is_some_and(contains_table),
    }
}

/// `text`, a reply still streaming in, without the line endings it stops at for now.
///
/// Only the text after a newline tells whether [`prepare`] makes it a hard break, which puts
/// spaces before it. Drawn early, the newline would leave the renderer with text that the next
/// line does not extend, so it would replace the whole reply and drop the selection in it.
pub(crate) fn without_trailing_line_endings(text: &str) -> &str {
    text.trim_end_matches(['\r', '\n'])
}

/// Adds the spans of the inline tags under `node` that are shown as written, in order.
fn collect_literal_inline_html(node: &Node, spans: &mut Vec<Range<usize>>) {
    match node {
        // An HTML block is the toolkit's, or drawn as written by `literal_html_block`.
        Node::Html(_) => {}
        Node::Paragraph(_) | Node::Heading(_) | Node::TableCell(_) => {
            collect_inline_html(node, spans);
        }
        _ => {
            for child in node.children().into_iter().flatten() {
                collect_literal_inline_html(child, spans);
            }
        }
    }
}

fn collect_inline_html(node: &Node, spans: &mut Vec<Range<usize>>) {
    match node {
        Node::Html(html) => {
            if let Some(position) = &html.position
                && is_inline_tag_drawn_as_written(&html.value)
            {
                spans.push(position.start.offset..position.end.offset);
            }
        }
        _ => collect_sibling_html(node.children().map_or(&[], Vec::as_slice), spans),
    }
}

/// Adds the spans of the tags among `siblings` that are shown as written. A formatting mark the
/// toolkit pairs with its closing tag among the same siblings is drawn as formatting, so its two
/// tags are left alone; one it cannot pair is drawn as written, as one item that cannot wrap.
fn collect_sibling_html(siblings: &[Node], spans: &mut Vec<Range<usize>>) {
    let mut index = 0;
    while index < siblings.len() {
        if let Some(close) = paired_mark_close(siblings, index) {
            collect_sibling_html(&siblings[index + 1..close], spans);
            index = close + 1;
            continue;
        }
        collect_inline_html(&siblings[index], spans);
        index += 1;
    }
}

/// The position of the tag among `siblings` that closes the formatting mark opened at `open`,
/// paired as gpui-base 1.1 pairs it: the first closing tag of the same name not taken by a
/// nested one. `None` when `open` opens no formatting mark or nothing closes it.
fn paired_mark_close(siblings: &[Node], open: usize) -> Option<usize> {
    let opening = toolkit_tag(&siblings[open]).filter(|tag| !tag.closing)?;
    if !TOOLKIT_INLINE_MARKS.contains(&opening.name.as_str()) {
        return None;
    }
    let mut depth = 0usize;
    for (index, sibling) in siblings.iter().enumerate().skip(open + 1) {
        match toolkit_tag(sibling) {
            Some(tag) if tag.name == opening.name && !tag.closing => depth += 1,
            Some(tag) if tag.name == opening.name => match depth.checked_sub(1) {
                Some(outer) => depth = outer,
                None => return Some(index),
            },
            _ => {}
        }
    }
    None
}

/// Reads `node` as gpui-base 1.1's `inline_html_tag` does. `None` for a node that is not an
/// inline tag, a self-closing tag, or a tag without a name.
fn toolkit_tag(node: &Node) -> Option<ToolkitTag> {
    let Node::Html(html) = node else {
        return None;
    };
    let inner = html.value.trim().strip_prefix('<')?.strip_suffix('>')?;
    if inner.ends_with('/') {
        return None;
    }
    let (closing, rest) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, inner),
    };
    let name: String = rest
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    (!name.is_empty()).then_some(ToolkitTag { closing, name })
}

/// Whether an inline `html` tag is shown as written. The toolkit draws a break or an image,
/// and hides a comment, a processing instruction or a declaration.
fn is_inline_tag_drawn_as_written(html: &str) -> bool {
    element_name(html).is_some_and(|name| {
        !(name.eq_ignore_ascii_case("br")
            || (name.eq_ignore_ascii_case("img") && !html.starts_with("</")))
    })
}

fn contains_table(node: &Node) -> bool {
    match node {
        Node::Table(_) => true,
        // Inline HTML such as a `<table>` mentioned in prose renders literally, never as a table.
        Node::Paragraph(_) | Node::Heading(_) => false,
        // The toolkit renders an HTML table as it does a markdown one.
        Node::Html(html) => !is_drawn_literally(&html.value) && has_table_element(&html.value),
        _ => node
            .children()
            .is_some_and(|children| children.iter().any(contains_table)),
    }
}

struct LiteralInlineHtml;

impl MarkdownPlugin for LiteralInlineHtml {
    fn name(&self) -> &str {
        "literal-inline-html"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Html(html) = node else {
            return None;
        };
        // The toolkit has already consumed paired formatting tags, and `prepare` escapes the
        // other kept tags into text. This keeps what reaches it anyway, from text `prepare`
        // could not parse, as one item that cannot wrap.
        is_inline_tag_drawn_as_written(&html.value)
            .then(|| MarkdownNode::new(self.name(), ()).text(html.value.clone()))
    }

    fn render_inline(
        &self,
        _: &MarkdownNode,
        _: &InlineRenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        None
    }
}

fn element_name(html: &str) -> Option<&str> {
    let tag = html.trim_start().strip_prefix('<')?;
    let name = tag
        .strip_prefix('/')
        .unwrap_or(tag)
        .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>'))
        .next()?;
    name.starts_with(|ch: char| ch.is_ascii_alphabetic())
        .then_some(name)
}

/// Whether an HTML block is shown as written, which its leading element decides. A block that
/// starts with a comment, a declaration or text is left to the toolkit.
fn is_drawn_literally(html: &str) -> bool {
    element_name(html).is_some_and(|name| {
        !NATIVE_HTML_BLOCK_ELEMENTS
            .iter()
            .any(|element| name.eq_ignore_ascii_case(element))
    })
}

fn literal_html_block(node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let Node::Html(html) = node else {
        return None;
    };
    is_drawn_literally(&html.value)
        .then(|| MarkdownNode::new("literal-html-block", ()).text(html.value.clone()))
}

/// Whether `html` has the start tag of a `table` element outside comments and attribute values,
/// where comments are read as the toolkit's HTML parser reads them.
///
/// Ceiling: this reads tags only, so a `<table>` inside the raw text of a nested `script`,
/// `style` or `textarea` element counts as one. Reading the toolkit's parsed HTML tree, should
/// it expose one, would remove the limit.
fn has_table_element(html: &str) -> bool {
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = after_comment(comment);
            continue;
        }
        // HTML reads a CDATA section, a processing instruction or a declaration outside SVG
        // and MathML as a comment that ends at the first `>`.
        if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.split_once('>').map_or("", |(_, after)| after);
            continue;
        }
        let name = element_name(rest);
        let is_end_tag = rest.starts_with("</");
        if !is_end_tag && name.is_some_and(|name| name.eq_ignore_ascii_case("table")) {
            return true;
        }
        rest = match name {
            Some(_) => after_tag(rest),
            None => &rest['<'.len_utf8()..],
        };
    }
    false
}

/// What follows the comment whose text, after its `<!--`, is `comment`. HTML ends `<!-->` and
/// `<!--->` at their first `>`, and any other comment at the first `-->`. Empty when the comment
/// never ends.
fn after_comment(comment: &str) -> &str {
    comment
        .strip_prefix('>')
        .or_else(|| comment.strip_prefix("->"))
        .unwrap_or_else(|| comment.split_once("-->").map_or("", |(_, after)| after))
}

/// What follows the `>` that ends the tag `tag` starts with, where a `>` inside a quoted
/// attribute value ends nothing. Empty when the tag never ends.
fn after_tag(tag: &str) -> &str {
    let mut open_quote = None;
    let mut value_is_next = false;
    for (index, ch) in tag.char_indices() {
        if let Some(quote) = open_quote {
            if ch == quote {
                open_quote = None;
            }
            continue;
        }
        match ch {
            '>' => return &tag[index + ch.len_utf8()..],
            '"' | '\'' if value_is_next => {
                open_quote = Some(ch);
                value_is_next = false;
            }
            '=' => value_is_next = true,
            _ if !ch.is_ascii_whitespace() => value_is_next = false,
            _ => {}
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::{
        CodeBlockSource, code_blocks, literal_markdown, parse, prepare, tab_stops,
        without_trailing_line_endings,
    };

    #[test]
    fn tab_stops_are_counted_as_the_toolkit_draws_them() {
        const MANY: usize = usize::MAX;
        for (text, expected) in [
            (
                "[a **b** c](u) and [d](v)",
                vec![(Some("[a **b** c](u)"), 1..=1), (Some("[d](v)"), 1..=1)],
            ),
            ("[a `b` c](u)", vec![(Some("[a `b` c](u)"), 3..=MANY)]),
            ("`a` [b](u)", vec![(Some("[b](u)"), 1..=MANY)]),
            (
                "[![a](p)](u) [![a](p) b](u)",
                vec![(Some("[![a](p) b](u)"), 1..=MANY)],
            ),
            ("```\na\n```\n\n    b", vec![(Some("```\na\n```"), 1..=1)]),
            ("<div><a href=\"u\">a</a></div>", vec![(None, 0..=MANY)]),
            (
                "[^n]: [a](u)\n\nb[^n]",
                vec![(Some("[^n]"), 1..=1), (None, 0..=MANY)],
            ),
        ] {
            let found: Vec<_> = tab_stops(text)
                .into_iter()
                .map(|stops| (stops.source.map(|source| &text[source]), stops.count))
                .collect();
            assert_eq!(found, expected, "{text:?}");
        }
    }

    #[test]
    fn a_tag_shown_as_written_is_escaped_into_text_and_formatting_is_left_alone() {
        for (text, expected) in [
            ("a <x-y z=\"*q*\"> b", "a \\<x\\-y z\\=\\\"\\*q\\*\\\"\\> b"),
            ("a </span> b", "a \\<\\/span\\> b"),
            ("a </img> b", "a \\<\\/img\\> b"),
            (
                "<b>bold</b> and <br> and <img src=x>",
                "<b>bold</b> and <br> and <img src=x>",
            ),
            ("a <!-- note --> b", "a <!-- note --> b"),
            ("a <b>b <i>c</b> d", "a <b>b \\<i\\>c</b> d"),
            ("<b><b>x</b></b> </b>", "<b><b>x</b></b> \\<\\/b\\>"),
            ("> quoted <x\n> y=1> b", "> quoted \\<x  \n> y\\=1\\> b"),
            ("<div>\n<x>\n</div>", "<div>\n<x>\n</div>"),
        ] {
            assert_eq!(prepare(text).markdown, expected, "{text:?}");
        }
    }

    #[test]
    fn each_line_of_a_streaming_paragraph_extends_what_was_drawn_before_it() {
        for line_ending in ["\n", "\r\n"] {
            let paragraph = ["one", "two", "three", "four"].join(line_ending);
            let mut drawn = String::new();
            for end in 1..=paragraph.len() {
                let next = prepare(without_trailing_line_endings(&paragraph[..end])).markdown;
                assert!(next.starts_with(&drawn), "{drawn:?} became {next:?}");
                drawn = next;
            }
        }
    }

    fn holds_table(text: &str) -> bool {
        prepare(text).has_table
    }

    #[test]
    fn a_delimiter_row_without_pipes_still_holds_a_table() {
        assert!(holds_table("first column\n:---\nvalue"));
    }

    #[test]
    fn a_table_tag_mentioned_in_prose_holds_no_table() {
        assert!(!holds_table("Wrap the rows in a <table> element."));
    }

    #[test]
    fn a_table_element_in_an_html_block_drawn_as_html_holds_a_table() {
        for text in [
            "<table><tr><td>cell</td></tr></table>",
            "<div>\n<TABLE>\n<tr><td>cell</td></tr>\n</TABLE>\n</div>",
            "<!-- note --><table><tr><td>cell</td></tr></table>",
            "<div data-note='a > b'><table></table></div>",
            "> <table><tr><td>cell</td></tr></table>",
        ] {
            assert!(holds_table(text), "{text:?}");
        }
    }

    #[test]
    fn an_html_block_drawn_literally_holds_no_table() {
        assert!(!holds_table(
            "<think>\n<table><tr><td>cell</td></tr></table>\n</think>"
        ));
    }

    #[test]
    fn a_tag_whose_name_only_starts_with_table_holds_no_table() {
        assert!(!holds_table("<div>\n<tablet>device</tablet>\n</div>"));
    }

    #[test]
    fn a_table_tag_that_is_not_an_element_holds_no_table() {
        for text in [
            "<!-- <table> -->",
            "<div>\n<!-- <table> -->\n</div>",
            "<div title=\"<table>\">text</div>",
            "<div>\n</table>\n</div>",
            "<div>\n<![CDATA[<table>]]>\n</div>",
            "<div>\n<?pi <table> ?>\n</div>",
        ] {
            assert!(!holds_table(text), "{text:?}");
        }
    }

    #[test]
    fn a_comment_closed_at_once_hides_nothing_after_it() {
        for comment in ["<!-->", "<!--->"] {
            let text = format!("<div>\n{comment}\n<table><tr><td>cell</td></tr></table>\n</div>");
            assert!(holds_table(&text), "{text:?}");
        }
    }

    #[test]
    fn literal_markdown_renders_as_the_text_it_was_made_from() {
        let text = "500. # Not *emphasis* <b>or</b> [a](link) `code` & so on\\";
        let root = parse(&literal_markdown(text)).expect("escaped text parses");

        assert_eq!(root.to_string(), text);
    }

    #[test]
    fn a_code_blocks_code_leaves_out_its_fences_and_the_indentation_of_its_container() {
        let markdown = "Top:\n\n```Python extra\nprint(1)\n```\n\n- item\n\n  ```rust\n  fn a() {}\n  ```\n\n> ```\n> quoted\n>   indented\n> ```\n\n   ~~~\n   tilde\n   ~~~";
        let fence =
            |from: usize, written: &str| from + markdown[from..].find(written).expect("written");

        assert_eq!(
            code_blocks(markdown),
            [
                CodeBlockSource {
                    start: fence(0, "```Python"),
                    lang: Some("Python".to_owned()),
                    code: "print(1)".to_owned(),
                },
                CodeBlockSource {
                    start: fence(0, "```rust"),
                    lang: Some("rust".to_owned()),
                    code: "fn a() {}".to_owned(),
                },
                CodeBlockSource {
                    start: fence(fence(0, "> "), "```"),
                    lang: None,
                    code: "quoted\n  indented".to_owned(),
                },
                CodeBlockSource {
                    start: fence(0, "~~~"),
                    lang: None,
                    code: "tilde".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn inline_code_indented_code_and_display_math_are_no_code_blocks() {
        for markdown in [
            "Run `ls` now.",
            "Run:\n\n    ls",
            "Run:\n\n    ```\n    ls\n    ```",
            "Run:\n\n\t```\n\tls",
            "$$\nx^2\n$$",
        ] {
            assert_eq!(code_blocks(markdown), [], "{markdown:?}");
        }
    }
}
