//! Keeps a single newline in a message a visible line break when the message is rendered as
//! markdown.
//!
//! CommonMark joins the lines of a paragraph with a space, while 3.x showed every line break the
//! model or the user wrote. [`keep_line_breaks`] turns the newlines that CommonMark would join
//! into hard breaks and leaves every other construct as written.
//!
//! Outside HTML blocks, this is a line scanner. Its ceiling: it recognises fenced code,
//! indented code, block quotes, list items, headings, thematic breaks, setext underlines and
//! table rows by their first characters only, so a link reference definition can get trailing
//! spaces on a line, which markdown ignores. It never changes a line inside a code block,
//! including one inside a block quote or a list item.
//! Upgrade path: take the paragraph spans from the markdown parser's AST.

use std::borrow::Cow;
use std::iter;
use std::ops::Range;

use markdown::mdast::Node;

use crate::markdown::literal_markdown;

const HARD_BREAK: &str = "  ";
const INDENTED_CODE_COLUMNS: usize = 4;
const TAB_COLUMNS: usize = 4;
const MIN_FENCE_LEN: usize = 3;
const MIN_THEMATIC_BREAK_LEN: usize = 3;
const MAX_ATX_LEVEL: usize = 6;
/// The most spaces after a list marker that still belong to the marker; more than this starts
/// indented code inside the item, and the item's content starts one column after the marker.
const MAX_MARKER_PADDING: usize = 4;

/// `text` with each newline that CommonMark would render as a space inside a paragraph made a
/// hard break. Line endings come out as `\n` whatever they were; fenced and indented code (also
/// inside a quote or a list item), HTML blocks, blank lines, list item boundaries, headings and
/// table rows keep their lines. A line that already ends in a hard break is not given another.
///
/// `root` is the syntax tree of `text` that `markdown::parse` reads, or `None` when it could
/// not be parsed, which leaves HTML blocks to the line scanner. `literal` holds byte ranges of
/// `text`, in order and apart, whose ASCII punctuation is escaped so that they render as
/// written. The block quote markers that start a line inside a range are left as they are.
pub fn keep_line_breaks<'a>(
    text: &'a str,
    root: Option<&Node>,
    literal: &[Range<usize>],
) -> Cow<'a, str> {
    if !text.contains('\n') && literal.is_empty() {
        return Cow::Borrowed(text);
    }
    let lines: Vec<Line<'_>> = text
        .split('\n')
        .map(|line| Line::new(line.strip_suffix('\r').unwrap_or(line)))
        .collect();
    let mut html_blocks = html_block_ranges(root).into_iter().peekable();
    let line_ends = text
        .match_indices('\n')
        .map(|(offset, _)| text[..offset].strip_suffix('\r').map_or(offset, str::len))
        .chain(iter::once(text.len()));
    let line_starts = iter::once(0).chain(text.match_indices('\n').map(|(offset, _)| offset + 1));
    let mut output = String::with_capacity(text.len() + lines.len() * HARD_BREAK.len());
    let mut scan = Scan::default();
    for (index, ((line, line_start), line_end)) in
        lines.iter().zip(line_starts).zip(line_ends).enumerate()
    {
        if index > 0 {
            output.push('\n');
        }
        push_line(&mut output, line, line_start, literal);
        while html_blocks.peek().is_some_and(|block| block.end < line_end) {
            html_blocks.next();
        }
        let in_html = html_blocks
            .peek()
            .is_some_and(|block| block.start <= line_end);
        if scan.takes_break(line, lines.get(index + 1)) && !in_html {
            output.push_str(HARD_BREAK);
        }
    }
    Cow::Owned(output)
}

/// Writes `line`, which starts at byte `start` of the text, escaping what of it falls inside
/// `literal` after its block quote markers.
fn push_line(output: &mut String, line: &Line<'_>, start: usize, literal: &[Range<usize>]) {
    let content_start = start + line.whole.len() - line.content.len();
    let end = start + line.whole.len();
    let mut written = start;
    for span in literal {
        let from = span.start.max(content_start).max(written);
        let to = span.end.min(end);
        if from >= to {
            continue;
        }
        output.push_str(&line.whole[written - start..from - start]);
        output.push_str(&literal_markdown(&line.whole[from - start..to - start]));
        written = to;
    }
    output.push_str(&line.whole[written - start..]);
}

fn html_block_ranges(root: Option<&Node>) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    if let Some(root) = root {
        collect_html_blocks(root, &mut ranges);
    }
    ranges
}

fn collect_html_blocks(node: &Node, ranges: &mut Vec<Range<usize>>) {
    match node {
        Node::Html(html) => {
            if let Some(position) = &html.position {
                ranges.push(position.start.offset..position.end.offset);
            }
        }
        Node::Root(_)
        | Node::Blockquote(_)
        | Node::List(_)
        | Node::ListItem(_)
        | Node::FootnoteDefinition(_) => {
            for child in node.children().into_iter().flatten() {
                collect_html_blocks(child, ranges);
            }
        }
        _ => {}
    }
}

/// A line split into the block quote markers it starts with and what follows them.
struct Line<'a> {
    whole: &'a str,
    quote_depth: usize,
    content: &'a str,
}

impl<'a> Line<'a> {
    fn new(whole: &'a str) -> Self {
        let mut content = whole;
        let mut quote_depth = 0;
        loop {
            let unindented = content.trim_start_matches(' ');
            let Some(rest) = unindented
                .strip_prefix('>')
                .filter(|_| content.len() - unindented.len() < INDENTED_CODE_COLUMNS)
            else {
                break;
            };
            content = rest.strip_prefix(' ').unwrap_or(rest);
            quote_depth += 1;
        }
        Self {
            whole,
            quote_depth,
            content,
        }
    }

    fn is_blank(&self) -> bool {
        self.content.trim().is_empty()
    }

    fn indent(&self) -> usize {
        indent_columns(self.content)
    }
}

#[derive(Default)]
struct Scan {
    fence: Option<Fence>,
    previous_blank: bool,
    in_indented_code: bool,
    /// The content column of each list item the current line may be inside, outermost first.
    list_columns: Vec<usize>,
    started: bool,
}

#[derive(Clone, Copy)]
struct Fence {
    marker: char,
    len: usize,
    quote_depth: usize,
}

impl Scan {
    /// Reads `line` and says whether it should end in a hard break, given the line after it.
    fn takes_break(&mut self, line: &Line<'_>, next: Option<&Line<'_>>) -> bool {
        let previous_blank = self.previous_blank || !self.started;
        self.started = true;
        self.previous_blank = line.is_blank();

        if let Some(fence) = self.fence {
            // A deeper quote marker inside the fence is code text, which never closes it.
            if line.quote_depth == fence.quote_depth && closes_fence(line.content, fence) {
                self.fence = None;
                return false;
            }
            if line.quote_depth >= fence.quote_depth {
                return false;
            }
            self.fence = None;
        }
        if self.previous_blank {
            return false;
        }
        let indent = line.indent();
        if previous_blank || (indent == 0 && interrupts_lists(line.content)) {
            self.leave_lists_left_of(indent);
        }
        let item_column = self.list_columns.last().copied().unwrap_or(0);
        if indent >= item_column + INDENTED_CODE_COLUMNS
            && (previous_blank || self.in_indented_code)
        {
            self.in_indented_code = true;
            return false;
        }
        self.in_indented_code = false;
        if let Some(column) = list_content_column(line.content) {
            self.leave_lists_left_of(indent + 1);
            self.list_columns.push(column);
        }
        if let Some(fence) = opens_fence(line.content, line.quote_depth) {
            self.fence = Some(fence);
            return false;
        }
        next.is_some_and(|next| continues_paragraph(next.content))
            && ends_a_paragraph_line(line.content)
    }

    /// Drops the list items that a line indented `indent` columns is no longer inside.
    fn leave_lists_left_of(&mut self, indent: usize) {
        while self
            .list_columns
            .last()
            .is_some_and(|column| *column > indent)
        {
            self.list_columns.pop();
        }
    }
}

fn indent_columns(line: &str) -> usize {
    line.chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(|c| if c == '\t' { TAB_COLUMNS } else { 1 })
        .sum()
}

fn opens_fence(content: &str, quote_depth: usize) -> Option<Fence> {
    let trimmed = content.trim_start();
    let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = trimmed.chars().take_while(|&c| c == marker).count();
    let info = &trimmed[len..];
    (len >= MIN_FENCE_LEN && !(marker == '`' && info.contains('`'))).then_some(Fence {
        marker,
        len,
        quote_depth,
    })
}

fn closes_fence(content: &str, fence: Fence) -> bool {
    let trimmed = content.trim();
    trimmed.len() >= fence.len && trimmed.chars().all(|c| c == fence.marker)
}

/// The column where the text of the list item that `content` starts begins, when it starts one.
/// Text indented to that column or further belongs to the item.
fn list_content_column(content: &str) -> Option<usize> {
    let indent = indent_columns(content);
    let trimmed = content.trim_start();
    if is_thematic_break(trimmed) {
        return None;
    }
    let marker_len = if trimmed.starts_with(['-', '*', '+']) {
        1
    } else {
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        let ends_number = trimmed[digits..].starts_with(['.', ')']);
        if !(1..=9).contains(&digits) || !ends_number {
            return None;
        }
        digits + 1
    };
    let after = &trimmed[marker_len..];
    if !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    let padding = after
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .count();
    let padding = if after.trim().is_empty() || padding > MAX_MARKER_PADDING {
        1
    } else {
        padding
    };
    Some(indent + marker_len + padding)
}

fn is_thematic_break(trimmed: &str) -> bool {
    let Some(marker) = trimmed
        .chars()
        .next()
        .filter(|c| matches!(c, '-' | '*' | '_'))
    else {
        return false;
    };
    let mut count = 0;
    for c in trimmed.chars() {
        if c == marker {
            count += 1;
        } else if !c.is_whitespace() {
            return false;
        }
    }
    count >= MIN_THEMATIC_BREAK_LEN
}

/// Whether `content`, starting in column 0, is a block that ends every open list item instead
/// of continuing its paragraph lazily.
fn interrupts_lists(content: &str) -> bool {
    is_atx_heading(content) || is_thematic_break(content) || opens_fence(content, 0).is_some()
}

fn is_atx_heading(trimmed: &str) -> bool {
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    (1..=MAX_ATX_LEVEL).contains(&hashes)
        && trimmed[hashes..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
}

fn is_setext_underline(trimmed: &str) -> bool {
    let trimmed = trimmed.trim_end();
    !trimmed.is_empty() && (trimmed.chars().all(|c| c == '=') || trimmed.chars().all(|c| c == '-'))
}

fn is_table_row(trimmed: &str) -> bool {
    trimmed.starts_with('|')
}

/// Whether `next` (a line's content after its quote markers) carries on the paragraph that the
/// line before it is in.
fn continues_paragraph(next: &str) -> bool {
    let trimmed = next.trim_start();
    !trimmed.is_empty()
        && opens_fence(next, 0).is_none()
        && list_content_column(next).is_none()
        && !is_atx_heading(trimmed)
        && !is_thematic_break(trimmed)
        && !is_setext_underline(trimmed)
        && !is_table_row(trimmed)
}

/// Whether `content` may take a hard break at its end: it is paragraph text that does not
/// already end in one.
fn ends_a_paragraph_line(content: &str) -> bool {
    let trimmed = content.trim_start();
    let trailing_backslashes = content.len() - content.trim_end_matches('\\').len();
    !is_atx_heading(trimmed)
        && !is_thematic_break(trimmed)
        && !is_setext_underline(trimmed)
        && !is_table_row(trimmed)
        && !content.ends_with(HARD_BREAK)
        && trailing_backslashes.is_multiple_of(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    fn kept(text: &str) -> String {
        keep_line_breaks(text, parse(text).as_ref(), &[]).into_owned()
    }

    #[test]
    fn a_single_newline_inside_a_paragraph_becomes_a_hard_break() {
        assert_eq!(kept("one\ntwo\nthree"), "one  \ntwo  \nthree");
    }

    #[test]
    fn text_without_a_newline_is_returned_as_it_is() {
        assert!(matches!(
            keep_line_breaks("just one line", None, &[]),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn blank_lines_between_paragraphs_are_left_alone() {
        assert_eq!(kept("one\n\ntwo\nthree\n"), "one\n\ntwo  \nthree\n");
    }

    #[test]
    fn html_blocks_keep_their_original_spaces_and_line_breaks() {
        assert_eq!(
            kept("<think>\n  thought \n</think>\n\none\ntwo"),
            "<think>\n  thought \n</think>\n\none  \ntwo"
        );
    }

    #[test]
    fn the_line_scanner_keeps_working_when_the_markdown_parser_panics() {
        // markdown 1.0.0 panics on this input. `Cargo.toml` allows any 1.x, so the release in
        // use is the one `Cargo.lock` holds.
        let text = "<b>x</b>\na\n===\n---\nb\n===";
        assert!(
            parse(text).is_none(),
            "the markdown parser no longer panics on this input, which markdown 1.0.0 does: \
             find an input the release in Cargo.lock panics on and use it here"
        );

        assert_eq!(kept(text), "<b>x</b>  \na\n===\n---\nb\n===");
    }

    #[test]
    fn existing_hard_breaks_are_not_doubled() {
        assert_eq!(kept("one  \ntwo\\\nthree"), "one  \ntwo\\\nthree");
        assert_eq!(
            kept("a literal backslash\\\\\nnext"),
            "a literal backslash\\\\  \nnext"
        );
    }

    #[test]
    fn a_fenced_code_block_is_untouched_but_its_surroundings_are_not() {
        assert_eq!(
            kept("before\none\n```rust\nlet a = 1;\nlet b = 2;\n```\nafter\nmore"),
            "before  \none\n```rust\nlet a = 1;\nlet b = 2;\n```\nafter  \nmore"
        );
        assert_eq!(kept("~~~\nx\ny\n~~~\nz\nw"), "~~~\nx\ny\n~~~\nz  \nw");
    }

    #[test]
    fn a_longer_fence_is_not_closed_by_a_shorter_one() {
        assert_eq!(
            kept("````\na\n```\nb\n````\nc\nd"),
            "````\na\n```\nb\n````\nc  \nd"
        );
    }

    #[test]
    fn a_fence_that_never_closes_leaves_the_rest_untouched() {
        assert_eq!(
            kept("intro\ntext\n```\ncode one\ncode two\n\nstill code\nlast"),
            "intro  \ntext\n```\ncode one\ncode two\n\nstill code\nlast"
        );
    }

    #[test]
    fn an_indented_code_block_is_untouched() {
        assert_eq!(
            kept("text\n\n    code one\n    code two\n\n    code three\nafter\nmore"),
            "text\n\n    code one\n    code two\n\n    code three\nafter  \nmore"
        );
    }

    #[test]
    fn a_line_indented_under_a_list_item_continues_it() {
        assert_eq!(
            kept("- item\n\n    more of it\n    and more"),
            "- item\n\n    more of it  \n    and more"
        );
    }

    #[test]
    fn list_item_boundaries_are_untouched() {
        assert_eq!(kept("- a\n- b\n* c\n+ d"), "- a\n- b\n* c\n+ d");
        assert_eq!(kept("1. a\n2. b\n3) c"), "1. a\n2. b\n3) c");
        assert_eq!(kept("intro\n- a\n- b"), "intro\n- a\n- b");
    }

    #[test]
    fn lines_continuing_a_list_item_get_breaks() {
        assert_eq!(kept("- a\n  still a\n- b"), "- a  \n  still a\n- b");
    }

    #[test]
    fn headings_rules_and_tables_are_untouched() {
        assert_eq!(kept("# Title\ntext\nmore"), "# Title\ntext  \nmore");
        assert_eq!(kept("text\n---\nmore\nlines"), "text\n---\nmore  \nlines");
        assert_eq!(kept("Setext\n======\nbody"), "Setext\n======\nbody");
        assert_eq!(
            kept("| a | b |\n| - | - |\n| 1 | 2 |"),
            "| a | b |\n| - | - |\n| 1 | 2 |"
        );
    }

    #[test]
    fn quoted_lines_keep_their_breaks() {
        assert_eq!(kept("> one\n> two"), "> one  \n> two");
    }

    #[test]
    fn crlf_input_is_treated_like_lf() {
        assert_eq!(kept("one\r\ntwo\r\n\r\nthree"), "one  \ntwo\n\nthree");
        assert_eq!(
            kept("a\r\n```\r\nx\r\ny\r\n```\r\nb\r\nc"),
            "a\n```\nx\ny\n```\nb  \nc"
        );
    }

    #[test]
    fn a_fenced_code_block_inside_a_quote_is_untouched() {
        assert_eq!(
            kept("> before\n> more\n> ```\n> code a\n> code b\n> ```\n> after\n> more"),
            "> before  \n> more\n> ```\n> code a\n> code b\n> ```\n> after  \n> more"
        );
        assert_eq!(
            kept(">> ```\n>> code a\n>> code b\nplain\nnext"),
            ">> ```\n>> code a\n>> code b\nplain  \nnext"
        );
    }

    #[test]
    fn a_quote_that_ends_ends_the_fence_inside_it() {
        assert_eq!(
            kept("> ```\n> code\n\nplain\ntext"),
            "> ```\n> code\n\nplain  \ntext"
        );
    }

    #[test]
    fn an_indented_code_block_inside_a_quote_is_untouched() {
        assert_eq!(
            kept("> text\n>\n>     code a\n>     code b\n> after\n> more"),
            "> text\n>\n>     code a\n>     code b\n> after  \n> more"
        );
    }

    #[test]
    fn an_indented_code_block_nested_in_a_list_item_is_untouched() {
        assert_eq!(
            kept("- item\n\n      code a\n      code b\n  after\n  more"),
            "- item\n\n      code a\n      code b\n  after  \n  more"
        );
        assert_eq!(
            kept("1. item\n\n       code a\n       code b"),
            "1. item\n\n       code a\n       code b"
        );
        assert_eq!(
            kept("- a\n  - b\n\n        code a\n        code b\n\n  para\n  more"),
            "- a\n  - b\n\n        code a\n        code b\n\n  para  \n  more"
        );
    }

    #[test]
    fn a_fence_nested_in_a_list_item_is_untouched() {
        assert_eq!(
            kept("- item\n  ```\n  code a\n  code b\n  ```\n  after\n  more"),
            "- item\n  ```\n  code a\n  code b\n  ```\n  after  \n  more"
        );
    }

    #[test]
    fn a_quoted_fence_line_inside_an_unquoted_fence_is_code() {
        assert_eq!(
            kept("```\n> ```\nstill code\nmore code\n```\nafter\nmore"),
            "```\n> ```\nstill code\nmore code\n```\nafter  \nmore"
        );
    }

    #[test]
    fn a_column_0_heading_rule_or_fence_ends_the_list_before_it() {
        for opener in ["# Heading", "***", "```\ncode\n```"] {
            let text = format!("- item\n{opener}\n\n    code a\n    code b");
            assert_eq!(kept(&text), text, "{opener:?}");
        }
    }

    #[test]
    fn a_growing_paragraph_gains_each_hard_break_when_its_next_line_begins() {
        let full = "one\ntwo\nsix";
        let shown: Vec<String> = (1..=full.len()).map(|end| kept(&full[..end])).collect();
        assert_eq!(
            shown,
            [
                "o",
                "on",
                "one",
                "one\n",
                "one  \nt",
                "one  \ntw",
                "one  \ntwo",
                "one  \ntwo\n",
                "one  \ntwo  \ns",
                "one  \ntwo  \nsi",
                "one  \ntwo  \nsix",
            ]
        );
    }
}
