//! Read-only Markdown shared by the chat, Library, and new-chat wizard.

use std::sync::LazyLock;

use gpui::{App, Entity, Window};
use gpui_component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, markdown_ast::Node,
};

use crate::links::open_link;
use crate::theme;

static EXTENSIONS: LazyLock<MarkdownExtensions> =
    LazyLock::new(|| MarkdownExtensions::default().plugin(LiteralInlineHtml));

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
        let tag = html.value.strip_prefix('<')?;
        let name = tag
            .strip_prefix('/')
            .unwrap_or(tag)
            .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>'))
            .next()?;

        // The toolkit has already consumed paired formatting tags. Its standalone inline
        // HTML renderer handles breaks and images. Keep other tags in the text it renders.
        if !name.starts_with(|ch: char| ch.is_ascii_alphabetic())
            || name.eq_ignore_ascii_case("br")
            || (name.eq_ignore_ascii_case("img") && !tag.starts_with('/'))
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
