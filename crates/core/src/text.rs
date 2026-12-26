//! Text formatting and sanitization shared across crates.

use std::collections::HashSet;
use std::error::Error;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// Formats an error and its sources in display order, separated by colons.
pub fn error_chain(error: &dyn Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        message.push_str(": ");
        message.push_str(&error.to_string());
        source = error.source();
    }
    message
}

/// `text` with its first letter in upper case.
pub fn sentence_case(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(letters)
        .collect()
}

/// A size in bytes as "512 B", "1.5 KB" or "2.0 MB", in powers of 1024.
pub fn format_size(bytes: u64) -> String {
    if bytes >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// The key an authored object's name is unique under within its kind (ADR-0018): the name trimmed
/// of surrounding whitespace, in Unicode lowercase.
pub fn folded_name(name: &str) -> String {
    name.trim().to_lowercase()
}

/// `first` when `taken` does not hold it, else the first of `numbered(2)`, `numbered(3)` and so
/// on that `taken` does not hold. `taken` is asked about each candidate as written, so a caller
/// whose names are unique ignoring case compares folded names there.
pub fn first_free_name(
    first: String,
    numbered: impl Fn(u64) -> String,
    taken: impl Fn(&str) -> bool,
) -> String {
    let mut candidate = first;
    let mut number = 1_u64;
    while taken(&candidate) {
        number += 1;
        candidate = numbered(number);
    }
    candidate
}

/// What a copy of the object named `source` is called: the first of "`source` (copy)",
/// "`source` (copy 2)" and so on that no name in `taken` equals as [`folded_name`] compares them.
pub fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = taken.into_iter().map(folded_name).collect();
    first_free_name(
        format!("{source} (copy)"),
        |number| format!("{source} (copy {number})"),
        |name| taken.contains(&folded_name(name)),
    )
}

/// Removes terminal control sequences from `input` while keeping the full-text index's
/// highlight markers U+0001 and U+0002, which `admc search` strips its marked hit text with and
/// then turns into its own bold delimiters, so an escape sequence a match splits is dropped
/// whole.
///
/// Strips:
/// - All C0 controls (U+0000–U+001F) except U+0001 (`HIGHLIGHT_START`) and U+0002
///   (`HIGHLIGHT_END`)
/// - U+007F DEL
/// - All C1 controls (U+0080–U+009F)
/// - ANSI/VT escape sequences: CSI (ESC [), OSC/DCS/SOS/PM/APC (ESC ] / P / X / ^ / _),
///   and bare ESC + any single character
pub fn strip_terminal_controls(input: &str) -> String {
    enum State {
        Normal,
        Esc,
        CsiSeq,
        OscSeq,
    }

    let mut out = String::with_capacity(input.len());
    let mut state = State::Normal;

    for c in input.chars() {
        match state {
            State::Normal => match c {
                '\u{0001}' | '\u{0002}' => out.push(c),
                '\u{001B}' => state = State::Esc,
                c if (c as u32) <= 0x1F => {}
                '\u{007F}' => {}
                c if (c as u32) >= 0x80 && (c as u32) <= 0x9F => {}
                _ => out.push(c),
            },
            State::Esc => match c {
                '[' => state = State::CsiSeq,
                ']' | 'P' | 'X' | '^' | '_' => state = State::OscSeq,
                _ => state = State::Normal,
            },
            State::CsiSeq => {
                // CSI sequence ends on any byte in the range 0x40–0x7E
                if ('\u{0040}'..='\u{007E}').contains(&c) {
                    state = State::Normal;
                }
            }
            State::OscSeq => match c {
                // BEL terminates OSC/DCS/SOS/PM/APC
                '\u{0007}' => state = State::Normal,
                // ST = ESC backslash; the ESC here transitions us back through Esc state
                '\u{001B}' => state = State::Esc,
                _ => {}
            },
        }
    }

    out
}

/// Keeps at most `max_bytes` bytes of `text`, cutting on a character boundary, and
/// appends "..." when anything was removed. Text of `max_bytes` bytes or fewer is
/// returned unchanged.
pub fn truncate_bytes_with_ellipsis(text: &str, max_bytes: usize) -> String {
    if text.len() > max_bytes {
        let end = text.floor_char_boundary(max_bytes);
        format!("{}...", &text[..end])
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        copy_name, first_free_name, strip_terminal_controls, truncate_bytes_with_ellipsis,
    };

    #[test]
    fn the_first_free_name_is_the_first_candidate_or_the_lowest_free_number_from_two() {
        let free = |taken: &[&str]| {
            first_free_name(
                "Lore".to_owned(),
                |number| format!("Lore {number}"),
                |name| taken.contains(&name),
            )
        };

        assert_eq!(free(&[]), "Lore");
        assert_eq!(free(&["Lore 2"]), "Lore");
        assert_eq!(free(&["Lore", "Lore 2", "Lore 4"]), "Lore 3");
    }

    #[test]
    fn a_copy_takes_the_first_copy_name_free_in_any_capitalisation() {
        for (taken, copy) in [
            (["Ada", "Bob (copy)", "Ada (copy 2)"], "Ada (copy)"),
            (["ADA (Copy)", "Ada (copy 4)", ""], "Ada (copy 2)"),
            (
                ["Ada (copy)", "ada (COPY 2) ", "Ada (copy 4)"],
                "Ada (copy 3)",
            ),
        ] {
            assert_eq!(copy_name("Ada", taken), copy, "{taken:?}");
        }
        assert_eq!(copy_name("Écho", ["éCHO (copy)"]), "Écho (copy 2)");
    }

    #[test]
    fn strip_controls_passes_plain_text() {
        assert_eq!(strip_terminal_controls("hello world"), "hello world");
    }

    #[test]
    fn strip_controls_removes_csi_sequence() {
        assert_eq!(
            strip_terminal_controls("before\x1b[31mRED\x1b[0mafter"),
            "beforeREDafter",
        );
    }

    #[test]
    fn strip_controls_removes_osc52() {
        assert_eq!(
            strip_terminal_controls("pre\x1b]52;c;U0VDUkVU\x07post"),
            "prepost",
        );
    }

    #[test]
    fn strip_controls_removes_osc_with_st_terminator() {
        assert_eq!(
            strip_terminal_controls("pre\x1b]0;title\x1b\\post"),
            "prepost",
        );
    }

    #[test]
    fn strip_controls_removes_bare_esc_plus_single_byte() {
        assert_eq!(strip_terminal_controls("\x1bcX"), "X");
    }

    #[test]
    fn strip_controls_preserves_fts_markers() {
        let input = "\u{1}word\u{2}";
        assert_eq!(strip_terminal_controls(input), "\u{1}word\u{2}");
    }

    #[test]
    fn strip_controls_removes_c0_except_markers() {
        // \t = U+0009, \0 = U+0000, \x03 = ETX: all C0 except U+0001 and U+0002
        let input = "\t\0\x03\u{1}hi\u{2}";
        assert_eq!(strip_terminal_controls(input), "\u{1}hi\u{2}");
    }

    #[test]
    fn strip_controls_removes_c1_range() {
        // U+0080 through U+009F are C1 controls
        let input = "a\u{0080}b\u{009f}c".to_string();
        assert_eq!(strip_terminal_controls(&input), "abc");
    }

    #[test]
    fn strip_controls_removes_del() {
        assert_eq!(strip_terminal_controls("a\x7fb"), "ab");
    }

    #[test]
    fn strip_controls_bare_esc_at_end_of_string_does_not_panic() {
        let input = "text\x1b";
        assert_eq!(strip_terminal_controls(input), "text");
    }

    #[test]
    fn truncate_bytes_with_ellipsis_cuts_on_a_char_boundary() {
        let text = format!("{}é", "a".repeat(39));
        assert_eq!(
            truncate_bytes_with_ellipsis(&text, 40),
            format!("{}...", "a".repeat(39))
        );
    }

    #[test]
    fn truncate_bytes_with_ellipsis_leaves_short_text_unchanged() {
        assert_eq!(
            truncate_bytes_with_ellipsis("alpha, beta", 40),
            "alpha, beta"
        );
    }

    #[test]
    fn truncate_bytes_with_ellipsis_keeps_exactly_max_bytes_then_appends() {
        let text = "b".repeat(41);
        assert_eq!(
            truncate_bytes_with_ellipsis(&text, 40),
            format!("{}...", "b".repeat(40))
        );
    }
}
