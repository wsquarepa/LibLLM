//! Lexer-driven helpers for splitting and validating SQL input.
//!
//! `is_statement_complete` returns true once the first top-level `;` is
//! observed outside of any string literal, line comment, block comment, or
//! parenthesised expression. The shell uses it to decide when to stop
//! accumulating continuation lines.
//!
//! `single_statement` accepts one statement, whose `;` may be left out. The one-shot
//! `db sql` runner uses it to reject multi-statement and blank input.

use thiserror::Error;

/// Why [`single_statement`] refuses SQL.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum NotOneStatement {
    #[error("db sql needs a SQL statement; the one given is blank")]
    Blank,
    #[error("db sql accepts a single statement; use db shell or .read for multi-statement scripts")]
    Several,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LexState {
    Code,
    SingleQuote,
    DoubleQuote,
    LineComment,
    BlockComment,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    idx: usize,
    state: LexState,
    paren_depth: u32,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a str) -> Self {
        Self {
            bytes: buf.as_bytes(),
            idx: 0,
            state: LexState::Code,
            paren_depth: 0,
        }
    }

    fn peek(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.idx + offset).copied()
    }

    /// Returns true if a top-level `;` was just consumed.
    fn step(&mut self) -> bool {
        let Some(byte) = self.peek(0) else {
            return false;
        };
        match self.state {
            LexState::Code => match byte {
                b'\'' => {
                    self.state = LexState::SingleQuote;
                    self.idx += 1;
                }
                b'"' => {
                    self.state = LexState::DoubleQuote;
                    self.idx += 1;
                }
                b'-' if self.peek(1) == Some(b'-') => {
                    self.state = LexState::LineComment;
                    self.idx += 2;
                }
                b'/' if self.peek(1) == Some(b'*') => {
                    self.state = LexState::BlockComment;
                    self.idx += 2;
                }
                b'(' => {
                    self.paren_depth += 1;
                    self.idx += 1;
                }
                b')' => {
                    self.paren_depth = self.paren_depth.saturating_sub(1);
                    self.idx += 1;
                }
                b';' if self.paren_depth == 0 => {
                    self.idx += 1;
                    return true;
                }
                _ => self.idx += 1,
            },
            LexState::SingleQuote => {
                if byte == b'\'' && self.peek(1) == Some(b'\'') {
                    self.idx += 2;
                } else if byte == b'\'' {
                    self.state = LexState::Code;
                    self.idx += 1;
                } else {
                    self.idx += 1;
                }
            }
            LexState::DoubleQuote => {
                if byte == b'"' && self.peek(1) == Some(b'"') {
                    self.idx += 2;
                } else if byte == b'"' {
                    self.state = LexState::Code;
                    self.idx += 1;
                } else {
                    self.idx += 1;
                }
            }
            LexState::LineComment => {
                if byte == b'\n' {
                    self.state = LexState::Code;
                }
                self.idx += 1;
            }
            LexState::BlockComment => {
                if byte == b'*' && self.peek(1) == Some(b'/') {
                    self.state = LexState::Code;
                    self.idx += 2;
                } else {
                    self.idx += 1;
                }
            }
        }
        false
    }
}

/// Where the first statement of `buf` ends: just after its first `;` outside of any quoted
/// string, comment, or paren group, if there is one.
fn first_statement_end(buf: &str) -> Option<usize> {
    let mut cursor = Cursor::new(buf);
    while cursor.idx < cursor.bytes.len() {
        if cursor.step() {
            return Some(cursor.idx);
        }
    }
    None
}

pub fn is_statement_complete(buf: &str) -> bool {
    first_statement_end(buf).is_some()
}

/// `buf` from its first byte that is neither whitespace nor part of a comment; empty when there is
/// none.
fn skip_blank(buf: &str) -> &str {
    let mut cursor = Cursor::new(buf);
    while cursor.idx < cursor.bytes.len() {
        if cursor.state == LexState::Code {
            let byte = cursor.bytes[cursor.idx];
            if byte.is_ascii_whitespace() {
                cursor.idx += 1;
                continue;
            }
            if byte == b'-' && cursor.peek(1) == Some(b'-') {
                cursor.state = LexState::LineComment;
                cursor.idx += 2;
                continue;
            }
            if byte == b'/' && cursor.peek(1) == Some(b'*') {
                cursor.state = LexState::BlockComment;
                cursor.idx += 2;
                continue;
            }
            return &buf[cursor.idx..];
        }
        cursor.step();
    }
    ""
}

/// True iff `buf` reads or sets the `query_only` pragma, with or without a schema name, in any
/// case and behind any comment. Keeps raw SQL from lifting the read-only mode that `--write` and
/// `.write on` govern.
pub fn touches_query_only_pragma(buf: &str) -> bool {
    let statement = skip_blank(buf).to_ascii_lowercase();
    statement.strip_prefix("pragma").is_some_and(|name| {
        let name = skip_blank(name);
        skip_blank(name.split_once('.').map_or(name, |(_, name)| name)).starts_with("query_only")
    })
}

/// Accepts `buf` when it holds one statement, with or without its `;`, and nothing after it but
/// whitespace and comments.
pub fn single_statement(buf: &str) -> Result<(), NotOneStatement> {
    let (statement, rest) = match first_statement_end(buf) {
        Some(end) => (&buf[..end - 1], &buf[end..]),
        None => (buf, ""),
    };
    if !skip_blank(rest).is_empty() {
        Err(NotOneStatement::Several)
    } else if skip_blank(statement).is_empty() {
        Err(NotOneStatement::Blank)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_is_complete_at_its_first_top_level_semicolon() {
        for (sql, complete) in [
            ("SELECT\n  1\n;", true),
            ("SELECT 1", false),
            ("SELECT 'abc;", false),
            ("SELECT 'it''s';", true),
            ("SELECT /* hi; */ 1", false),
            ("SELECT /* hi */ 1;", true),
            ("SELECT 1 -- hi;", false),
            ("SELECT 1 -- hi\n;", true),
            ("SELECT (1; 2)", false),
            (r#"SELECT "col;name" FROM t;"#, true),
            (r#"SELECT "col;name"#, false),
        ] {
            assert_eq!(is_statement_complete(sql), complete, "{sql}");
        }
    }

    #[test]
    fn a_single_statement_needs_no_semicolon_and_nothing_may_follow_it() {
        for (sql, accepted) in [
            ("SELECT 1", Ok(())),
            ("SELECT 1 -- bye;", Ok(())),
            ("SELECT 1;   \n  ", Ok(())),
            ("SELECT 1; /* bye */ -- bye\n", Ok(())),
            ("SELECT 'a;b'", Ok(())),
            ("SELECT 1; SELECT 2;", Err(NotOneStatement::Several)),
            ("SELECT 1; SELECT 2", Err(NotOneStatement::Several)),
            ("SELECT 1;\n-- and\nSELECT 2", Err(NotOneStatement::Several)),
            ("", Err(NotOneStatement::Blank)),
            (" \n-- nothing\n", Err(NotOneStatement::Blank)),
            (" ; ", Err(NotOneStatement::Blank)),
        ] {
            assert_eq!(single_statement(sql), accepted, "{sql:?}");
        }
    }

    #[test]
    fn the_query_only_pragma_is_found_in_every_form() {
        for (sql, found) in [
            ("PRAGMA query_only = OFF;", true),
            ("pragma QUERY_ONLY = off;", true),
            ("PRAGMA main.query_only = OFF;", true),
            ("PRAGMA query_only;", true),
            ("/* c */ PRAGMA query_only = OFF", true),
            ("-- c\nPRAGMA/**/query_only = OFF", true),
            ("PRAGMA journal_mode = WAL;", false),
            ("SELECT * FROM query_only;", false),
        ] {
            assert_eq!(touches_query_only_pragma(sql), found, "{sql:?}");
        }
    }
}
