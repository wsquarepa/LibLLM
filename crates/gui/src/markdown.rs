//! Read-only Markdown shared by the chat, Library, and new-chat wizard.

use std::sync::LazyLock;

use gpui::{App, Entity, Window};
use gpui_component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, markdown_ast::Node,
};

use crate::links::open_link;
use crate::theme;

// The leading element decides whether the block stays with gpui-base 0.11's HTML renderer.
// Tags nested in native HTML blocks still follow that renderer's rules. Use a native fallback
// when the toolkit exposes one for unsupported elements within HTML blocks.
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
    "script",
    "section",
    "strong",
    "style",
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
