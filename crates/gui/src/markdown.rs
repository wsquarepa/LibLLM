//! Read-only Markdown shared by the chat, Library, and new-chat wizard.

use std::any::Any;
use std::panic::catch_unwind;
use std::sync::LazyLock;

use gpui::{App, Entity, Window};
use gpui_component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, markdown_ast::Node,
};
use markdown::{ParseOptions, to_mdast};

use crate::links::open_link;
use crate::theme;

const OPAQUE_PANIC_PAYLOAD: &str = "<panic payload is not a string>";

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
        Err(payload) => {
            let panic = panic_message(payload.as_ref());
            tracing::warn!(purpose, failure = "parser_panic", panic, "markdown.parse");
            None
        }
    }
}

/// The message a panic was raised with, or a placeholder when its payload is not a string.
fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or(OPAQUE_PANIC_PAYLOAD)
}

/// Whether `text` has a table anywhere in it, written as markdown or as HTML. `false` for text
/// that cannot be parsed.
pub(crate) fn holds_table(text: &str) -> bool {
    parse(text, "table_detection").is_some_and(|root| contains_table(&root))
}

fn contains_table(node: &Node) -> bool {
    match node {
        Node::Table(_) => true,
        // Inline HTML such as a `<table>` mentioned in prose renders literally, never as a table.
        Node::Paragraph(_) | Node::Heading(_) => false,
        // The toolkit renders an HTML table as it does a markdown one.
        Node::Html(html) => html.value.to_ascii_lowercase().contains("<table"),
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

fn literal_html_block(node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let Node::Html(html) = node else {
        return None;
    };
    let name = element_name(&html.value)?;
    if NATIVE_HTML_BLOCK_ELEMENTS
        .iter()
        .any(|element| name.eq_ignore_ascii_case(element))
    {
        return None;
    }
    Some(MarkdownNode::new("literal-html-block", ()).text(html.value.clone()))
}

#[cfg(test)]
mod tests {
    use std::any::Any;

    use super::{OPAQUE_PANIC_PAYLOAD, holds_table, panic_message};

    #[test]
    fn a_panic_message_is_read_from_either_string_payload_or_replaced() {
        let payloads: [(Box<dyn Any + Send>, &str); 3] = [
            (Box::new("borrowed"), "borrowed"),
            (Box::new(String::from("owned")), "owned"),
            (Box::new(7_u32), OPAQUE_PANIC_PAYLOAD),
        ];

        for (payload, expected) in payloads {
            assert_eq!(panic_message(payload.as_ref()), expected);
        }
    }

    #[test]
    fn a_delimiter_row_without_pipes_still_holds_a_table() {
        assert!(holds_table("first column\n:---\nvalue"));
    }

    #[test]
    fn a_table_tag_mentioned_in_prose_holds_no_table() {
        assert!(!holds_table("Wrap the rows in a <table> element."));
    }
}
