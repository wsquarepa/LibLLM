//! Keeps a single newline in a message a visible line break when the message is rendered as
//! markdown.
//!
//! CommonMark joins the lines of a paragraph with a space, while 3.x showed every line break the
//! model or the user wrote. [`keep_line_breaks`] turns the newlines that CommonMark would join
//! into hard breaks and leaves every other construct as written.
//!
//! The newlines come from the parsed syntax tree: a newline inside a `Text` node is a soft
//! break, because a hard break is a `Break` node, and code, HTML blocks, tables and the line
//! boundaries between blocks hold no `Text` newline. A newline inside an inline tag that is
//! shown as written is a soft break too, since the tag is part of a paragraph.

use std::borrow::Cow;
use std::ops::Range;

use markdown::mdast::Node;

use crate::markdown::literal_markdown;

const HARD_BREAK: &str = "  ";
/// A `>` indented this far is not a block quote marker.
const INDENTED_CODE_COLUMNS: usize = 4;

/// A change to the text, at a byte offset or over a byte range of it.
enum Edit {
    /// Ends the line that ends at this offset with a hard break.
    HardBreak(usize),
    /// Escapes the range so that it renders as written.
    Literal(Range<usize>),
}

impl Edit {
    fn start(&self) -> usize {
        match self {
            Self::HardBreak(at) => *at,
            Self::Literal(range) => range.start,
        }
    }
}

/// `text` with each newline that CommonMark would render as a space inside a paragraph made a
/// hard break. Line endings come out as `\n` whatever they were; fenced and indented code (also
/// inside a quote or a list item), HTML blocks, blank lines, list item boundaries, headings and
/// table rows keep their lines. A line of a paragraph that already ends in a hard break is not
/// given another.
///
/// `root` is the syntax tree of `text` that `markdown::parse` reads, or `None` when it could
/// not be parsed, which changes only its line endings: the renderer then shows the source as plain
/// text with its line breaks. `literal` holds byte ranges of `text`, in order and apart, whose
/// ASCII punctuation is escaped so that they render as written. The block quote markers that
/// start a line inside a range are left as they are.
pub fn keep_line_breaks<'a>(
    text: &'a str,
    root: Option<&Node>,
    literal: &[Range<usize>],
) -> Cow<'a, str> {
    let Some(root) = root else {
        return with_unix_line_endings(Cow::Borrowed(text));
    };
    if !text.contains('\n') && literal.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut edits = Vec::new();
    collect_text_breaks(text, root, &mut edits);
    for span in literal {
        collect_literal(text, span, &mut edits);
    }
    edits.sort_by_key(Edit::start);

    let mut output = String::with_capacity(text.len() + edits.len() * HARD_BREAK.len());
    let mut written = 0;
    for edit in &edits {
        match edit {
            Edit::HardBreak(at) => {
                output.push_str(&text[written..*at]);
                output.push_str(HARD_BREAK);
                written = *at;
            }
            Edit::Literal(range) => {
                output.push_str(&text[written..range.start]);
                output.push_str(&literal_markdown(&text[range.clone()]));
                written = range.end;
            }
        }
    }
    output.push_str(&text[written..]);
    with_unix_line_endings(Cow::Owned(output))
}

fn with_unix_line_endings(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        text
    }
}

/// Adds a hard break for each newline in the source of the `Text` nodes under `node`. Their
/// source, not their value, is searched: a character reference or an escape changes the value.
fn collect_text_breaks(text: &str, node: &Node, edits: &mut Vec<Edit>) {
    if let Node::Text(node_text) = node
        && let Some(position) = &node_text.position
    {
        let start = position.start.offset;
        edits.extend(
            text[start..position.end.offset]
                .match_indices('\n')
                .map(|(offset, _)| Edit::HardBreak(line_end(text, start + offset))),
        );
    }
    for child in node.children().into_iter().flatten() {
        collect_text_breaks(text, child, edits);
    }
}

/// The offset where the line that ends with the newline at `newline` stops: before a `\r` that
/// comes right before it.
fn line_end(text: &str, newline: usize) -> usize {
    if text[..newline].ends_with('\r') {
        newline - 1
    } else {
        newline
    }
}

/// Adds the escapes for `span`, line by line so that the quote markers that start a continued
/// line stay unescaped, and a hard break at the end of each line the span continues past.
fn collect_literal(text: &str, span: &Range<usize>, edits: &mut Vec<Edit>) {
    let mut line_start = text[..span.start]
        .rfind('\n')
        .map_or(0, |newline| newline + 1);
    while line_start < span.end {
        let newline = text[line_start..]
            .find('\n')
            .map_or(text.len(), |offset| line_start + offset);
        let content_start = line_start + quote_marker_len(&text[line_start..newline]);
        let content_end = if newline < text.len() {
            line_end(text, newline)
        } else {
            newline
        };
        let piece = span.start.max(content_start)..span.end.min(content_end);
        if piece.start < piece.end {
            edits.push(Edit::Literal(piece));
        }
        if newline < span.end {
            edits.push(Edit::HardBreak(content_end));
        }
        line_start = newline + 1;
    }
}

/// The length of the block quote markers that `line` starts with, each with the space after it.
/// Such a `>` is always a marker: one that begins a line ends the paragraph it would continue, so
/// no tag continues with it.
fn quote_marker_len(line: &str) -> usize {
    let mut rest = line;
    loop {
        let unindented = rest.trim_start_matches(' ');
        let Some(after_marker) = unindented
            .strip_prefix('>')
            .filter(|_| rest.len() - unindented.len() < INDENTED_CODE_COLUMNS)
        else {
            return line.len() - rest.len();
        };
        rest = after_marker.strip_prefix(' ').unwrap_or(after_marker);
    }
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
    fn inline_code_that_spans_two_lines_gains_no_spaces() {
        assert_eq!(
            kept("run `admc preset\nlist` now\nthen stop"),
            "run `admc preset\nlist` now  \nthen stop"
        );
    }

    #[test]
    fn lines_that_are_not_paragraph_text_keep_their_newlines_as_written() {
        for text in [
            "$$\nx\ny\n$$",
            "![alt\ntext](x.png)",
            "[ref]: http://x\n    \"title\"",
        ] {
            assert_eq!(kept(text), text);
        }
    }

    #[test]
    fn a_line_that_only_looks_like_a_block_start_keeps_its_break() {
        assert_eq!(kept("one\n2. two\nthree"), "one  \n2. two  \nthree");
        assert_eq!(kept("one\n| a | b |\ntwo"), "one  \n| a | b |  \ntwo");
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
    fn text_the_parser_cannot_read_is_passed_on_unchanged() {
        // markdown 1.0.0 panics on this input. `Cargo.toml` allows any 1.x, so the release in
        // use is the one `Cargo.lock` holds.
        let text = "<b>x</b>\na\n===\n---\nb\n===";
        assert!(
            parse(text).is_none(),
            "the markdown parser no longer panics on this input, which markdown 1.0.0 does: \
             find an input the release in Cargo.lock panics on and use it here"
        );

        assert_eq!(kept(text), text);
        assert_eq!(kept(&text.replace('\n', "\r\n")), text);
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
