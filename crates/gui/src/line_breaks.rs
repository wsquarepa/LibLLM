//! Keeps a single newline in a message a visible line break when the message is rendered as
//! markdown.
//!
//! CommonMark joins the lines of a paragraph with a space, while 3.x showed every line break the
//! model or the user wrote. [`keep_line_breaks`] turns the newlines that CommonMark would join
//! into hard breaks and leaves every other construct as written.
//!
//! This is a line scanner, not a markdown parser. Its ceiling: it recognises fenced code,
//! indented code, list items, headings, thematic breaks, setext underlines and table rows by
//! their first characters only, so an unusual construct (an HTML block, a link reference
//! definition) can get trailing spaces on a line, which markdown ignores. It never changes a line
//! inside a code block. Upgrade path: take the paragraph spans from the markdown parser's AST.

use std::borrow::Cow;

const HARD_BREAK: &str = "  ";
const INDENTED_CODE_COLUMNS: usize = 4;
const TAB_COLUMNS: usize = 4;
const MIN_FENCE_LEN: usize = 3;
const MIN_THEMATIC_BREAK_LEN: usize = 3;
const MAX_ATX_LEVEL: usize = 6;
/// A list item's continuation lines are indented at least this far.
const LIST_CONTINUATION_COLUMNS: usize = 2;

/// `text` with each newline that CommonMark would render as a space inside a paragraph made a
/// hard break. Line endings come out as `\n` whatever they were; fenced and indented code, blank
/// lines, list item boundaries, headings and table rows keep their lines, and a line that already
/// ends in a hard break is not given another.
pub fn keep_line_breaks(text: &str) -> Cow<'_, str> {
    if !text.contains('\n') {
        return Cow::Borrowed(text);
    }
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut output = String::with_capacity(text.len() + lines.len() * HARD_BREAK.len());
    let mut scan = Scan::default();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        output.push_str(line);
        let next = lines.get(index + 1).copied();
        if scan.takes_break(line, next) {
            output.push_str(HARD_BREAK);
        }
    }
    Cow::Owned(output)
}

#[derive(Default)]
struct Scan {
    fence: Option<Fence>,
    previous_blank: bool,
    in_indented_code: bool,
    in_list: bool,
    started: bool,
}

#[derive(Clone, Copy)]
struct Fence {
    marker: char,
    len: usize,
}

impl Scan {
    /// Reads `line` and says whether it should end in a hard break, given the line after it.
    fn takes_break(&mut self, line: &str, next: Option<&str>) -> bool {
        let previous_blank = self.previous_blank || !self.started;
        self.started = true;
        self.previous_blank = is_blank(line);

        if let Some(fence) = self.fence {
            if closes_fence(line, fence) {
                self.fence = None;
            }
            return false;
        }
        if self.previous_blank {
            return false;
        }
        let indent = indent_columns(line);
        if indent >= INDENTED_CODE_COLUMNS
            && (previous_blank || self.in_indented_code)
            && !self.in_list
        {
            self.in_indented_code = true;
            return false;
        }
        self.in_indented_code = false;
        if is_list_marker(line) {
            self.in_list = true;
        } else if previous_blank && indent < LIST_CONTINUATION_COLUMNS {
            self.in_list = false;
        }
        if let Some(fence) = opens_fence(line) {
            self.fence = Some(fence);
            return false;
        }
        next.is_some_and(continues_paragraph) && ends_a_paragraph_line(line)
    }
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn indent_columns(line: &str) -> usize {
    line.chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(|c| if c == '\t' { TAB_COLUMNS } else { 1 })
        .sum()
}

fn opens_fence(line: &str) -> Option<Fence> {
    let trimmed = line.trim_start();
    let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = trimmed.chars().take_while(|&c| c == marker).count();
    let info = &trimmed[len..];
    (len >= MIN_FENCE_LEN && !(marker == '`' && info.contains('`')))
        .then_some(Fence { marker, len })
}

fn closes_fence(line: &str, fence: Fence) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= fence.len && trimmed.chars().all(|c| c == fence.marker)
}

fn is_list_marker(line: &str) -> bool {
    let trimmed = line.trim_start();
    if is_thematic_break(trimmed) {
        return false;
    }
    let after_bullet = trimmed
        .strip_prefix(['-', '*', '+'])
        .filter(|rest| rest.is_empty() || rest.starts_with([' ', '\t']));
    if after_bullet.is_some() {
        return true;
    }
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    (1..=9).contains(&digits)
        && trimmed[digits..]
            .strip_prefix(['.', ')'])
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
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

/// Whether `next` carries on the paragraph that the line before it is in.
fn continues_paragraph(next: &str) -> bool {
    let trimmed = next.trim_start();
    !is_blank(next)
        && opens_fence(next).is_none()
        && !is_list_marker(next)
        && !is_atx_heading(trimmed)
        && !is_thematic_break(trimmed)
        && !is_setext_underline(trimmed)
        && !is_table_row(trimmed)
}

/// Whether `line` may take a hard break at its end: it is paragraph text that does not already
/// end in one.
fn ends_a_paragraph_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let trailing_backslashes = line.len() - line.trim_end_matches('\\').len();
    !is_atx_heading(trimmed)
        && !is_thematic_break(trimmed)
        && !is_setext_underline(trimmed)
        && !is_table_row(trimmed)
        && !line.ends_with(HARD_BREAK)
        && trailing_backslashes.is_multiple_of(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(text: &str) -> String {
        keep_line_breaks(text).into_owned()
    }

    #[test]
    fn a_single_newline_inside_a_paragraph_becomes_a_hard_break() {
        assert_eq!(kept("one\ntwo\nthree"), "one  \ntwo  \nthree");
    }

    #[test]
    fn text_without_a_newline_is_returned_as_it_is() {
        assert!(matches!(
            keep_line_breaks("just one line"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn blank_lines_between_paragraphs_are_left_alone() {
        assert_eq!(kept("one\n\ntwo\nthree\n"), "one\n\ntwo  \nthree\n");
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
    fn a_growing_reply_only_ever_extends_the_text_already_shown() {
        let full = "one\ntwo\nthree";
        let mut previous = String::new();
        for end in 0..=full.len() {
            let now = kept(&full[..end]);
            assert!(
                now.starts_with(&previous) || previous.ends_with('\n'),
                "{previous:?} then {now:?}"
            );
            previous = now;
        }
    }
}
