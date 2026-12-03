//! Macros: named templates the composer expands with positional arguments (ADR-0021).
//!
//! # Template grammar
//!
//! A template is text with placeholders, which [`expand`] fills from the arguments: the text
//! after the Macro name. Numbered placeholders take whitespace-separated arguments, with no
//! quoting, and indices start at 1.
//!
//! - `{{}}` is the whole argument text, exactly as given.
//! - `{{N}}` is argument N.
//! - `{{N..M}}` or `{{N...M}}` is arguments N through M, joined by single spaces.
//! - `{{N..}}` or `{{N...}}`, a tail, is argument N and every one after it, joined by single
//!   spaces.
//!
//! Whitespace just inside the braces is ignored, so `{{ 2... }}` is `{{2...}}`, but whitespace
//! between an index and its dots is not. An argument that was not given expands to nothing, so
//! `{{3}}` with two arguments is empty.
//!
//! These placeholders are always invalid:
//!
//! - any other text between the braces, such as `{{foo}}`
//! - index 0
//! - a range whose start is greater than its end
//! - a range spanning more than 256 indices
//!
//! These rules hold only for a template without `{{}}`, since `{{}}` already uses every argument:
//!
//! - the highest index is at most 256
//! - the numbered placeholders cover every index from 1 to the highest, with no gap
//! - no `{{N}}` falls inside a range or a tail
//!
//! Repeating `{{N}}` and overlapping ranges are allowed.
//!
//! The name placeholders `{{char}}`, `{{user}}`, `{{ char }}` and `{{ user }}` pass through as
//! written, for name substitution to fill later (ADR-0022). `\{{` writes a literal `{{`, dropping
//! the backslash and leaving what follows as text, and a `{{` with no `}}` after it is literal.

const MAX_MACRO_PLACEHOLDER_RANGE: usize = 256;

/// A stored Macro: its name and its template, kept as written whether or not it is valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Macro {
    pub name: String,
    pub template: String,
}

/// Why a name cannot be a Macro's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MacroNameError {
    /// Nothing is left once surrounding whitespace is trimmed.
    #[error("a macro needs a name")]
    Empty,
    /// A run names its Macro up to the first whitespace, so a name holding any cannot be run.
    #[error("a macro name cannot contain whitespace")]
    Whitespace,
}

/// Checks the name rule: a name is not empty after trimming and holds no whitespace, as
/// [`char::is_whitespace`] defines it. Returns the first rule `name` breaks, in that order.
pub fn check_macro_name(name: &str) -> Result<(), MacroNameError> {
    if name.trim().is_empty() {
        Err(MacroNameError::Empty)
    } else if name.contains(char::is_whitespace) {
        Err(MacroNameError::Whitespace)
    } else {
        Ok(())
    }
}

/// A template error carrying the original text of the offending placeholder.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MacroError {
    #[error("{placeholder} is not a valid macro placeholder.")]
    InvalidPlaceholder { placeholder: String },
    #[error("Indices in {placeholder} start at 1.")]
    ZeroIndex { placeholder: String },
    #[error("The range in {placeholder} is inverted because its start is greater than its end.")]
    InvertedRange { placeholder: String },
    #[error("{placeholder} spans more than {MAX_MACRO_PLACEHOLDER_RANGE} indices.")]
    RangeTooWide { placeholder: String },
    #[error("{placeholder} overlaps with {range}.")]
    OverlappingSingle { placeholder: String, range: String },
    #[error("Index {index} in {placeholder} exceeds the limit of {MAX_MACRO_PLACEHOLDER_RANGE}.")]
    IndexLimit { placeholder: String, index: usize },
    #[error("{placeholder} requires consecutive indices from 1, but index {index} is missing.")]
    Gap { placeholder: String, index: usize },
}

#[derive(Clone, Copy)]
enum Placeholder {
    All,
    Single(usize),
    Range { start: usize, end: Option<usize> },
}

enum ScanItem<'a> {
    Escape(usize),
    Positional {
        start: usize,
        text: &'a str,
        placeholder: Placeholder,
    },
}

/// Checks `template` against the grammar of this module's documentation, independently of any
/// arguments.
///
/// # Errors
///
/// Returns a [MacroError] for a malformed placeholder or invalid positional coverage.
pub fn validate(template: &str) -> Result<(), MacroError> {
    validate_placeholders(&scan_template(template)?)
}

/// Expands `template` by the grammar of this module's documentation.
///
/// `arguments` is the text after the Macro name with the one whitespace character separating
/// them removed; `{{}}` writes it exactly, and the numbered placeholders split it on whitespace.
///
/// # Errors
///
/// Returns a [MacroError] for a malformed placeholder or invalid positional coverage.
pub fn expand(template: &str, arguments: &str) -> Result<String, MacroError> {
    let items = scan_template(template)?;
    validate_placeholders(&items)?;

    let args: Vec<_> = arguments.split_whitespace().collect();
    let mut result = String::with_capacity(template.len());
    let mut cursor = 0;
    for item in items {
        match item {
            ScanItem::Escape(offset) => {
                result.push_str(&template[cursor..offset]);
                cursor = offset + 1;
            }
            ScanItem::Positional {
                start,
                text,
                placeholder,
            } => {
                result.push_str(&template[cursor..start]);
                match placeholder {
                    Placeholder::All => result.push_str(arguments),
                    Placeholder::Single(index) => {
                        if let Some(arg) = args.get(index - 1) {
                            result.push_str(arg);
                        }
                    }
                    Placeholder::Range { start, end } => {
                        let from = (start - 1).min(args.len());
                        let to = end.unwrap_or(args.len()).min(args.len());
                        result.push_str(&args[from..to].join(" "));
                    }
                }
                cursor = start + text.len();
            }
        }
    }
    result.push_str(&template[cursor..]);
    Ok(result)
}

fn parse_index(text: &str, placeholder: &str) -> Result<usize, MacroError> {
    let index = text.parse().map_err(|_| MacroError::InvalidPlaceholder {
        placeholder: placeholder.to_owned(),
    })?;
    if index == 0 {
        return Err(MacroError::ZeroIndex {
            placeholder: placeholder.to_owned(),
        });
    }
    Ok(index)
}

fn parse_placeholder(content: &str, text: &str) -> Result<Placeholder, MacroError> {
    let content = content.trim();
    if content.is_empty() {
        return Ok(Placeholder::All);
    }
    if let Some((start, end)) = content
        .split_once("...")
        .or_else(|| content.split_once(".."))
    {
        let start = parse_index(start, text)?;
        if end.is_empty() {
            return Ok(Placeholder::Range { start, end: None });
        }

        let end = parse_index(end, text)?;
        if start > end {
            return Err(MacroError::InvertedRange {
                placeholder: text.to_owned(),
            });
        }
        if end - start >= MAX_MACRO_PLACEHOLDER_RANGE {
            return Err(MacroError::RangeTooWide {
                placeholder: text.to_owned(),
            });
        }
        return Ok(Placeholder::Range {
            start,
            end: Some(end),
        });
    }
    Ok(Placeholder::Single(parse_index(content, text)?))
}

fn scan_template(template: &str) -> Result<Vec<ScanItem<'_>>, MacroError> {
    let mut items = Vec::new();
    let mut closings = template.match_indices("}}").map(|(offset, _)| offset);
    let mut cursor = 0;
    for (start, _) in template.match_indices("{{") {
        if start < cursor {
            continue;
        }
        if start > 0 && template.as_bytes()[start - 1] == b'\\' {
            items.push(ScanItem::Escape(start - 1));
            continue;
        }
        let inner_start = start + 2;
        let Some(end) = closings.find(|&end| end >= inner_start) else {
            continue;
        };
        let content = &template[inner_start..end];
        cursor = end + 2;
        if matches!(content, "char" | "user" | " char " | " user ") {
            continue;
        }

        let text = &template[start..cursor];
        items.push(ScanItem::Positional {
            start,
            text,
            placeholder: parse_placeholder(content, text)?,
        });
    }
    Ok(items)
}

fn validate_placeholders(items: &[ScanItem<'_>]) -> Result<(), MacroError> {
    let mut highest = (0, "");
    for item in items {
        if let ScanItem::Positional {
            text, placeholder, ..
        } = *item
        {
            let index = match placeholder {
                Placeholder::All => return Ok(()),
                Placeholder::Single(index) => index,
                Placeholder::Range { start, end } => end.unwrap_or(start),
            };
            if index > highest.0 {
                highest = (index, text);
            }
        }
    }

    let (highest_index, highest_placeholder) = highest;
    if highest_index == 0 {
        return Ok(());
    }
    if highest_index > MAX_MACRO_PLACEHOLDER_RANGE {
        return Err(MacroError::IndexLimit {
            placeholder: highest_placeholder.to_owned(),
            index: highest_index,
        });
    }

    let mut ranges = [None; MAX_MACRO_PLACEHOLDER_RANGE];
    for item in items {
        if let ScanItem::Positional {
            text,
            placeholder: Placeholder::Range { start, end },
            ..
        } = *item
        {
            ranges[start - 1..end.unwrap_or(highest_index)].fill(Some(text));
        }
    }

    let mut covered = ranges.map(|range| range.is_some());
    for item in items {
        if let ScanItem::Positional {
            text,
            placeholder: Placeholder::Single(index),
            ..
        } = *item
        {
            if let Some(range) = ranges[index - 1] {
                return Err(MacroError::OverlappingSingle {
                    placeholder: text.to_owned(),
                    range: range.to_owned(),
                });
            }
            covered[index - 1] = true;
        }
    }

    if let Some(gap) = covered[..highest_index]
        .iter()
        .position(|&is_covered| !is_covered)
    {
        return Err(MacroError::Gap {
            placeholder: highest_placeholder.to_owned(),
            index: gap + 1,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{MacroError, MacroNameError, check_macro_name, expand, validate};
    use crate::files::file_reference_ranges;

    #[test]
    fn expand_all_args() {
        let result = expand("Refactor: {{}}", "fn foo() {}").unwrap();
        assert_eq!(result, "Refactor: fn foo() {}");
    }

    #[test]
    fn expand_single_positional() {
        let result = expand("Hello {{1}}", "world").unwrap();
        assert_eq!(result, "Hello world");
    }

    #[test]
    fn expand_multiple_positional() {
        let result = expand("Compare {{1}} with {{2}}", "apples oranges").unwrap();
        assert_eq!(result, "Compare apples with oranges");
    }

    #[test]
    fn expand_positional_out_of_bounds() {
        let result = expand("A={{1}} B={{2}} C={{3}}", "only two").unwrap();
        assert_eq!(result, "A=only B=two C=");
    }

    #[test]
    fn expand_range_two_dots() {
        let result = expand("Items: {{1..3}}", "a b c d").unwrap();
        assert_eq!(result, "Items: a b c");
    }

    #[test]
    fn expand_range_three_dots() {
        let result = expand("Items: {{1...3}}", "a b c d").unwrap();
        assert_eq!(result, "Items: a b c");
    }

    #[test]
    fn expand_range_out_of_bounds() {
        let result = expand("Items: {{1..5}}", "a b").unwrap();
        assert_eq!(result, "Items: a b");
    }

    #[test]
    fn expand_greedy_two_dots() {
        let result = expand("{{1}} {{2}} rest: {{3..}}", "a b c d e").unwrap();
        assert_eq!(result, "a b rest: c d e");
    }

    #[test]
    fn expand_greedy_three_dots() {
        let result = expand("{{1}} {{2}} rest: {{3...}}", "a b c d e").unwrap();
        assert_eq!(result, "a b rest: c d e");
    }

    #[test]
    fn expand_greedy_out_of_bounds() {
        let result = expand("{{1}} {{2}} rest: {{3..}}", "a b").unwrap();
        assert_eq!(result, "a b rest: ");
    }

    #[test]
    fn expand_mixed_positional_and_greedy() {
        let result = expand("From {{1}} to {{2}}: {{3..}}", "en fr hello world").unwrap();
        assert_eq!(result, "From en to fr: hello world");
    }

    #[test]
    fn expand_no_placeholders() {
        let result = expand("Just a template", "ignored args").unwrap();
        assert_eq!(result, "Just a template");
    }

    #[test]
    fn expand_empty_args() {
        let result = expand("Hello {{}}", "").unwrap();
        assert_eq!(result, "Hello ");
    }

    #[test]
    fn expand_empty_args_positional() {
        let result = expand("A={{1}}", "").unwrap();
        assert_eq!(result, "A=");
    }

    #[test]
    fn overlap_range_and_single_errors() {
        assert_eq!(
            expand("{{1..3}} {{2}}", "a b c").unwrap_err(),
            MacroError::OverlappingSingle {
                placeholder: "{{2}}".to_owned(),
                range: "{{1..3}}".to_owned()
            }
        );
    }

    #[test]
    fn overlap_greedy_and_single_errors() {
        assert_eq!(
            expand("{{3..}} {{5}}", "a b c d e").unwrap_err(),
            MacroError::OverlappingSingle {
                placeholder: "{{5}}".to_owned(),
                range: "{{3..}}".to_owned()
            }
        );
    }

    #[test]
    fn single_outside_range_ok() {
        let result = expand("{{1..2}} and {{3}}", "a b c").unwrap();
        assert_eq!(result, "a b and c");
    }

    #[test]
    fn zero_index_errors() {
        assert_eq!(
            expand("{{0}}", "a").unwrap_err(),
            MacroError::ZeroIndex {
                placeholder: "{{0}}".to_owned()
            }
        );
    }

    #[test]
    fn invalid_placeholder_errors() {
        assert_eq!(
            expand("{{abc}}", "a").unwrap_err(),
            MacroError::InvalidPlaceholder {
                placeholder: "{{abc}}".to_owned()
            }
        );
    }

    #[test]
    fn range_start_greater_than_end_errors() {
        assert_eq!(
            expand("{{3..1}}", "a b c").unwrap_err(),
            MacroError::InvertedRange {
                placeholder: "{{3..1}}".to_owned()
            }
        );
    }

    #[test]
    fn all_placeholder_preserves_whitespace() {
        let result = expand("Say: {{}}", "  hello   world  ").unwrap();
        assert_eq!(result, "Say:   hello   world  ");
    }

    #[test]
    fn multiple_all_placeholders() {
        let result = expand("{{}} and {{}}", "test").unwrap();
        assert_eq!(result, "test and test");
    }

    #[test]
    fn gap_in_indices_errors() {
        assert_eq!(
            expand("{{1}} {{3}}", "a b c").unwrap_err(),
            MacroError::Gap {
                placeholder: "{{3}}".to_owned(),
                index: 2
            }
        );
    }

    #[test]
    fn range_exceeding_cap_errors() {
        assert_eq!(
            expand("{{1..1000000000}}", "a").unwrap_err(),
            MacroError::RangeTooWide {
                placeholder: "{{1..1000000000}}".to_owned()
            }
        );
    }

    #[test]
    fn range_at_cap_boundary_ok() {
        let result = expand("{{1..256}}", "a b c");
        assert!(result.is_ok());
    }

    #[test]
    fn single_index_exceeding_cap_errors() {
        assert_eq!(
            expand("{{257}}", "a").unwrap_err(),
            MacroError::IndexLimit {
                placeholder: "{{257}}".to_owned(),
                index: 257
            }
        );
    }

    #[test]
    fn greedy_without_preceding_errors() {
        assert_eq!(
            expand("{{5..}}", "a b c d e").unwrap_err(),
            MacroError::Gap {
                placeholder: "{{5..}}".to_owned(),
                index: 1
            }
        );
    }

    #[test]
    fn greedy_with_all_preceding_ok() {
        let result = expand("{{1}} {{2}} {{3..}}", "a b c d e").unwrap();
        assert_eq!(result, "a b c d e");
    }

    #[test]
    fn escape_backslash_opening_braces() {
        let result = expand("literal \\{{}} here", "args").unwrap();
        assert_eq!(result, "literal {{}} here");
    }

    #[test]
    fn escape_mixed_with_real_placeholder() {
        let result = expand("real={{}} escaped=\\{{}}", "hello").unwrap();
        assert_eq!(result, "real=hello escaped={{}}");
    }

    #[test]
    fn range_covers_all_indices() {
        let result = expand("{{1..3}} then {{4}}", "a b c d").unwrap();
        assert_eq!(result, "a b c then d");
    }

    #[test]
    fn greedy_covers_rest() {
        let result = expand("first={{1}} rest={{2..}}", "a b c d").unwrap();
        assert_eq!(result, "first=a rest=b c d");
    }

    #[test]
    fn at_token_in_template_survives_expansion() {
        // A template that hardcodes a file reference keeps the @-token intact
        // so the send-time pipeline (start_streaming) sees it as any other
        // typed token and resolves it the same way.
        let result = expand("Refactor @./src/foo.rs to be: {{}}", "idiomatic").unwrap();
        let refs = file_reference_ranges(&result);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].path(), "./src/foo.rs");
    }

    #[test]
    fn at_token_in_arg_survives_expansion() {
        // A bare @-path passed as a macro argument keeps its shape.
        let result = expand("Refactor {{1}}", "@./src/foo.rs").unwrap();
        let refs = file_reference_ranges(&result);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].path(), "./src/foo.rs");
    }

    #[test]
    fn quoted_at_token_in_template_survives() {
        // Quoted @-paths pass through macro expansion intact so the tokeniser
        // still captures the full spaced path after substitution.
        let template = r#"Summarise @"Lecture 29 notes.pdf": {{}}"#;
        let result = expand(template, "two paragraphs").unwrap();
        let refs = file_reference_ranges(&result);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].path(), "Lecture 29 notes.pdf");
    }

    #[test]
    fn name_placeholders_pass_through_as_written() {
        let template = "¿{{char}} {{user}} {{ char }} {{ user }} {{ 1 }}?";
        validate(template).unwrap();
        assert_eq!(
            expand(template, "hello").unwrap(),
            "¿{{char}} {{user}} {{ char }} {{ user }} hello?"
        );
    }

    #[test]
    fn escaped_name_and_unknown_placeholders_become_literal() {
        let template = r"\{{char}} \{{unknown}} {{1}}";
        validate(template).unwrap();
        assert_eq!(
            expand(template, "hello").unwrap(),
            "{{char}} {{unknown}} hello"
        );
    }

    #[test]
    fn an_escape_before_a_third_brace_leaves_the_placeholder_literal() {
        let template = r"\{{{1}}";
        validate(template).unwrap();
        assert_eq!(expand(template, "hello").unwrap(), "{{{1}}");
    }

    #[test]
    fn unclosed_opening_braces_remain_literal() {
        let template = r"{{1}} ends with {{ and \{{";
        validate(template).unwrap();
        assert_eq!(
            expand(template, "hello").unwrap(),
            "hello ends with {{ and {{"
        );
    }

    #[test]
    fn a_space_before_the_dots_of_a_tail_makes_the_placeholder_invalid() {
        assert_eq!(
            expand("{{ 1 }} | {{ 2 ... }}", "a b").unwrap_err(),
            MacroError::InvalidPlaceholder {
                placeholder: "{{ 2 ... }}".to_owned()
            }
        );
    }

    #[test]
    fn positional_arguments_split_on_whitespace_without_quoting() {
        assert_eq!(
            expand("{{ 1 }} | {{ 2... }}", " \t\"two\u{2003}words\" \n extra  ").unwrap(),
            "\"two | words\" extra"
        );
    }

    #[test]
    fn whole_arguments_exempt_overlap_gaps_and_highest_index_limit() {
        let template = "{{2..3}} {{3}} {{4...}} {{5}} {{257}} | {{}}";
        validate(template).unwrap();
        assert_eq!(
            expand(template, "a b c d e").unwrap(),
            "b c c d e e  | a b c d e"
        );
    }

    #[test]
    fn whole_arguments_do_not_exempt_invalid_placeholders() {
        for placeholder in [
            "{{0}}",
            "{{0...}}",
            "{{1..0}}",
            "{{3...1}}",
            "{{ 1...257 }}",
            "{{ foo }}",
        ] {
            let template = format!("{{{{}}}} {placeholder}");
            let error = validate(&template).unwrap_err();
            assert!(error.to_string().contains(placeholder));
            assert_eq!(expand(&template, "").unwrap_err(), error);
            assert_eq!(expand(&template, "a b c").unwrap_err(), error);
        }
    }

    #[test]
    fn highest_index_limit_applies_to_ranges_and_tails() {
        for placeholder in ["{{2..257}}", "{{257...}}"] {
            assert_eq!(
                validate(placeholder).unwrap_err(),
                MacroError::IndexLimit {
                    placeholder: placeholder.to_owned(),
                    index: 257
                }
            );
        }
        validate("{{1..255}} {{256...}}").unwrap();
        validate("{{1000..1255}} {{}}").unwrap();
    }

    #[test]
    fn repeated_singles_and_overlapping_ranges_are_allowed() {
        let template = "{{1}} {{1}} | {{2..3}} {{3...}}";
        validate(template).unwrap();
        assert_eq!(expand(template, "a b c d").unwrap(), "a a | b c c d");
    }

    #[test]
    fn arguments_are_expanded_only_once() {
        assert_eq!(expand("{{1}}", "{{unknown}}").unwrap(), "{{unknown}}");
    }

    #[test]
    fn overlap_and_gap_errors_name_the_original_placeholder() {
        for (template, placeholder) in [
            ("{{1...3}} {{ 2 }}", "{{ 2 }}"),
            ("{{1}} {{ 3... }}", "{{ 3... }}"),
            (r"\{{}} {{ 2 }}", "{{ 2 }}"),
        ] {
            let error = validate(template).unwrap_err();
            assert!(error.to_string().contains(placeholder));
            assert_eq!(expand(template, "a b c").unwrap_err(), error);
        }
    }

    #[test]
    fn a_name_is_valid_when_it_is_not_empty_and_holds_no_whitespace() {
        assert_eq!(check_macro_name("tr"), Ok(()));
        assert_eq!(check_macro_name("é-{x}_1"), Ok(()));
        assert_eq!(check_macro_name(""), Err(MacroNameError::Empty));
        assert_eq!(check_macro_name(" \t\n"), Err(MacroNameError::Empty));
        assert_eq!(check_macro_name("a b"), Err(MacroNameError::Whitespace));
        assert_eq!(check_macro_name(" lead"), Err(MacroNameError::Whitespace));
        assert_eq!(
            check_macro_name("nb\u{a0}sp"),
            Err(MacroNameError::Whitespace)
        );
    }
}
