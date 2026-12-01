//! Read-only Markdown shared by the chat, Library, and new-chat wizard.

use std::panic::catch_unwind;
use std::sync::LazyLock;

use gpui::{App, Entity, Window};
use gpui_component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, markdown_ast::Node,
};
use markdown::{ParseOptions, to_mdast};

use crate::line_breaks::keep_line_breaks;
use crate::links::open_link;
use crate::theme;

// The leading element decides whether the block stays with gpui-base 0.11's HTML renderer.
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

static EXTENSIONS: LazyLock<MarkdownExtensions> = LazyLock::new(|| {
    MarkdownExtensions::default()
        .plugin(LiteralInlineHtml)
        .block_parser(literal_html_block)
});

pub(crate) fn read_only_markdown(
    state: &Entity<TextViewState>,
    window: &Window,
    cx: &App,
) -> TextView {
    theme::focus_ring(
        TextView::new(state).markdown_extensions(EXTENSIONS.clone()),
        state.read(cx).focus_handle().is_focused(window),
        cx,
    )
    .on_link_click(open_link)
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
/// toolkit renders. `None` when the parser refuses the text or panics on it, which is logged
/// with `purpose`, what the tree was wanted for.
pub(crate) fn parse(text: &str, purpose: &'static str) -> Option<Node> {
    // Like the toolkit, contain markdown-rs panics on model and user input.
    let parsed = catch_unwind(|| {
        let mut options = ParseOptions::gfm();
        options.constructs.math_flow = true;
        to_mdast(text, &options)
    });
    match parsed {
        Ok(Ok(root)) => Some(root),
        Ok(Err(error)) => {
            tracing::warn!(purpose, failure = "parse_error", rule_id = %error.rule_id, "markdown.parse");
            None
        }
        // The payload is not logged: a slicing panic quotes the text being parsed, which is a
        // private message body. The default panic hook has already printed it to stderr.
        Err(_) => {
            tracing::warn!(purpose, failure = "parser_panic", "markdown.parse");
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

/// Prepares `text` for the renderer from one parse of it.
pub(crate) fn prepare(text: &str) -> PreparedMarkdown {
    let root = parse(text, "message_preparation");
    PreparedMarkdown {
        markdown: keep_line_breaks(text, root.as_ref()).into_owned(),
        has_table: root.as_ref().is_some_and(contains_table),
    }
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
        let name = element_name(&html.value)?;

        // The toolkit has already consumed paired formatting tags. Its standalone inline
        // HTML renderer handles breaks and images. Comments, processing instructions and
        // declarations are deliberately left to the toolkit, which hides them.
        if name.eq_ignore_ascii_case("br")
            || (name.eq_ignore_ascii_case("img") && !html.value.starts_with("</"))
        {
            return None;
        }
        Some(MarkdownNode::new(self.name(), ()).text(html.value.clone()))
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
    use super::{literal_markdown, parse, prepare};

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
        let root = parse(&literal_markdown(text), "test").expect("escaped text parses");

        assert_eq!(root.to_string(), text);
    }
}
