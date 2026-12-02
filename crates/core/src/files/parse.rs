//! Tokenise `@<path>` references at word boundaries.

use std::path::{Path, PathBuf};

/// Byte range of one `@<path>` token within the raw multi-line input,
/// expressed as (`line`, `start`..`end`) where offsets index into the
/// line returned by `raw.split('\n')`. `end` is exclusive and points one
/// past the final path byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReference {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub raw: String,
}

impl FileReference {
    /// The path component of the token, without the leading `@` and
    /// with any surrounding double quotes stripped. `@notes.md` yields
    /// `notes.md`; `@"Lecture 29 notes.pdf"` yields `Lecture 29 notes.pdf`.
    pub fn path(&self) -> &str {
        let after_at = &self.raw[1..];
        if after_at.len() >= 2 && after_at.starts_with('"') && after_at.ends_with('"') {
            &after_at[1..after_at.len() - 1]
        } else {
            after_at
        }
    }

    /// True if the token uses the quoted form `@"..."`.
    pub fn is_quoted(&self) -> bool {
        let after_at = self.raw.get(1..).unwrap_or("");
        after_at.len() >= 2 && after_at.starts_with('"') && after_at.ends_with('"')
    }
}

/// Find every `@<path>` token in `raw` anchored at a word boundary: start
/// of input, after a whitespace character, or immediately after a newline.
/// A `\@` prefix escapes the token and is not returned.
///
/// Two forms are recognised:
///
/// - **Bare:** `@` followed by one or more non-whitespace, non-quote
///   characters. Token ends at the next whitespace byte or end of line.
/// - **Quoted:** `@"..."` (`@` immediately followed by `"`). Token
///   ends at the next `"` on the same line. This lets paths with
///   spaces survive the tokeniser. An unterminated quote (no closing
///   `"` on the same line) is not a token.
///
/// Empty tokens (`@` alone, `@""`) are ignored.
pub fn file_reference_ranges(raw: &str) -> Vec<FileReference> {
    let mut out: Vec<FileReference> = Vec::new();
    for (line_idx, line) in raw.split('\n').enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] != b'@' {
                i += 1;
                continue;
            }
            let is_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
            if !is_boundary {
                i += 1;
                continue;
            }
            let start = i;
            let after_at = start + 1;
            let end_opt = if after_at < bytes.len() && bytes[after_at] == b'"' {
                // Quoted form: find the closing quote on this line.
                let search_from = after_at + 1;
                line[search_from..]
                    .find('"')
                    .map(|rel| search_from + rel + 1)
            } else {
                // Bare form: scan to whitespace.
                let mut e = after_at;
                while e < bytes.len() && !bytes[e].is_ascii_whitespace() {
                    e += 1;
                }
                Some(e)
            };
            let Some(end) = end_opt else {
                i = after_at;
                continue;
            };
            let raw_slice = &line[start..end];
            if !is_empty_token(raw_slice) {
                out.push(FileReference {
                    line: line_idx,
                    start,
                    end,
                    raw: raw_slice.to_owned(),
                });
            }
            i = end.max(i + 1);
        }
    }
    out
}

/// True for tokens whose path component is empty: `@` alone (bare, no
/// chars after), or `@""` (quoted with no content).
fn is_empty_token(raw: &str) -> bool {
    let after_at = match raw.strip_prefix('@') {
        Some(rest) => rest,
        None => return true,
    };
    if after_at.is_empty() {
        return true;
    }
    if after_at == "\"\"" {
        return true;
    }
    false
}

/// Expands `~` and `~/...` against the home directory and joins a relative
/// path onto `cwd`; absolute paths are returned unchanged.
pub fn expand_path(raw: &str, cwd: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if raw == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_has_no_ranges() {
        assert!(file_reference_ranges("hello world").is_empty());
    }

    #[test]
    fn single_at_start_matches() {
        let refs = file_reference_ranges("@notes.md summarise");
        assert_eq!(
            refs,
            vec![FileReference {
                line: 0,
                start: 0,
                end: 9,
                raw: "@notes.md".to_owned(),
            }]
        );
        assert_eq!(refs[0].path(), "notes.md");
    }

    #[test]
    fn at_mid_word_is_ignored() {
        assert!(file_reference_ranges("email@example.com").is_empty());
    }

    #[test]
    fn escaped_at_is_ignored() {
        assert!(file_reference_ranges("prefix \\@literal text").is_empty());
    }

    #[test]
    fn multiple_tokens_on_same_line() {
        let refs = file_reference_ranges("see @a.md and @b.md please");
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].raw, "@a.md");
        assert_eq!(refs[1].raw, "@b.md");
    }

    #[test]
    fn token_after_newline_is_word_boundary() {
        let refs = file_reference_ranges("line one\n@notes.md");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].line, 1);
        assert_eq!(refs[0].start, 0);
    }

    #[test]
    fn trailing_whitespace_terminates_token() {
        let refs = file_reference_ranges("@foo.md\n");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].raw, "@foo.md");
    }

    #[test]
    fn bare_at_is_not_a_token() {
        assert!(file_reference_ranges("@ bare").is_empty());
    }

    #[test]
    fn path_with_tilde_is_captured_verbatim() {
        let refs = file_reference_ranges("read @~/notes/list.md");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].path(), "~/notes/list.md");
    }

    #[test]
    fn empty_input_has_no_ranges() {
        assert!(file_reference_ranges("").is_empty());
    }

    #[test]
    fn token_captures_trailing_punctuation() {
        // Tokenizer stops at whitespace, so `@file.md,` includes the comma.
        // This test pins the current behaviour so a future refactor that
        // strips trailing punctuation is caught explicitly.
        let refs = file_reference_ranges("see @file.md, here");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].raw, "@file.md,");
        assert_eq!(refs[0].path(), "file.md,");
    }

    #[test]
    fn quoted_token_captures_spaces() {
        let refs = file_reference_ranges(r#"read @"Lecture 29 notes.pdf" please"#);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].raw, r#"@"Lecture 29 notes.pdf""#);
        assert_eq!(refs[0].path(), "Lecture 29 notes.pdf");
        assert!(refs[0].is_quoted());
    }

    #[test]
    fn quoted_token_next_to_plain_text() {
        let refs = file_reference_ranges(r#"@"a b.md"rest"#);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].raw, r#"@"a b.md""#);
        assert_eq!(refs[0].path(), "a b.md");
    }

    #[test]
    fn unterminated_quote_yields_no_token() {
        let refs = file_reference_ranges(r#"read @"Lecture 29 notes"#);
        assert!(refs.is_empty());
    }

    #[test]
    fn empty_quoted_token_is_ignored() {
        let refs = file_reference_ranges(r#"nothing @"" here"#);
        assert!(refs.is_empty());
    }

    #[test]
    fn quoted_does_not_cross_newline() {
        let refs = file_reference_ranges("@\"foo\nbar\"");
        assert!(
            refs.is_empty(),
            "no closing quote on same line means no token"
        );
    }

    #[test]
    fn bare_and_quoted_tokens_coexist() {
        let refs = file_reference_ranges(r#"cmp @a.md with @"b c.md""#);
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].path(), "a.md");
        assert!(!refs[0].is_quoted());
        assert_eq!(refs[1].path(), "b c.md");
        assert!(refs[1].is_quoted());
    }

    #[test]
    fn expand_path_resolves_a_relative_path_against_the_working_directory() {
        let cwd = Path::new("/work");
        assert_eq!(
            expand_path("notes/plan.md", cwd),
            PathBuf::from("/work/notes/plan.md")
        );
        assert_eq!(expand_path("./a.md", cwd), PathBuf::from("/work/./a.md"));
        assert_eq!(
            expand_path("Lecture 29 notes.pdf", cwd),
            PathBuf::from("/work/Lecture 29 notes.pdf")
        );
        assert_eq!(
            expand_path("~other/a.md", cwd),
            PathBuf::from("/work/~other/a.md"),
            "only the user's own home is expanded"
        );
    }

    #[cfg(unix)]
    #[test]
    fn expand_path_keeps_an_absolute_path() {
        assert_eq!(
            expand_path("/etc/notes.md", Path::new("/work")),
            PathBuf::from("/etc/notes.md")
        );
    }

    #[test]
    fn expand_path_expands_a_tilde_against_the_home_directory() {
        let home = dirs::home_dir().expect("the test runs with a home directory");
        let cwd = Path::new("/work");
        assert_eq!(expand_path("~/notes/a.md", cwd), home.join("notes/a.md"));
        assert_eq!(expand_path("~", cwd), home);
    }
}
