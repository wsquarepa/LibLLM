//! The code-block highlighter of read-only Markdown views (ADR-0017): the toolkit's syntect
//! highlighter, made incremental so a block that grows while a reply streams is parsed only from
//! its last complete line rather than from its first on every append.
//!
//! [`language_name`], [`find_syntax`], [`semantic_name`] and [`resolve_styles`] are faithful
//! copies of gpui-component's `highlighter/language_name.rs` and `highlighter/syntect_backend.rs`
//! at the pinned gpui-kit revision, which are private to the toolkit; only paths were adjusted.
//! [`parse`] is that file's `parse` with a parse state to resume from. The copies must be synced
//! again whenever the gpui-component pin changes;
//! `gpui_component_resolves_to_the_copied_gpui_kit_revision` fails when it does, as a reminder.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use gpui::{App, HighlightStyle, SharedString};
use gpui_base::TextViewDefaults;
use gpui_base::input::HighlightStyleResolver;
use gpui_component::{ActiveTheme as _, Theme};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

/// How many blocks a highlighter can resume: the one streaming and a few drawn beside it.
const CACHED_BLOCKS: usize = 4;

/// Installs a [`CodeHighlighter`] in the active theme's highlight colours as every text view's
/// code-block highlighter, and again after every change to the theme: `Theme::sync_base` installs
/// the toolkit's own highlighter in place of this one on each. A text view keeps a block's styles
/// while the highlighter is the same, so each install recolours the blocks already on screen.
/// Call once, after the toolkit is initialised.
pub(crate) fn install_for_theme(cx: &mut App) {
    install(cx);
    cx.observe_global::<Theme>(install).detach();
}

fn install(cx: &mut App) {
    let highlighter = CodeHighlighter::new(cx.theme().highlight_theme.clone());
    TextViewDefaults::global(cx)
        .with_code_block_highlighter(move |block| {
            highlighter.highlight(block.lang().as_deref(), &block.code())
        })
        .install(cx);
}

/// Highlights code blocks in the colours of one highlight theme, resuming each block from where
/// it last highlighted that block.
pub(crate) struct CodeHighlighter {
    resolver: Arc<dyn HighlightStyleResolver>,
    /// The most recently highlighted blocks, most recent first, at most [`CACHED_BLOCKS`].
    blocks: Mutex<Vec<Parsed>>,
}

/// A block's code up to and including its last line break, as syntect left it there.
///
/// Invariant: `parser`, `scopes` and `highlights` are exactly what [`parse`] leaves after parsing
/// `prefix` from a fresh state of `syntax`. Syntect's state at a line break depends only on the
/// syntax and the text before it, so code in `syntax` that starts with `prefix` parsed on from
/// here gets exactly the highlights a parse from its first line gets. Nothing is resumed for any
/// other code, so a cached state never colours code it was not parsed from.
struct Parsed {
    syntax: &'static SyntaxReference,
    prefix: String,
    parser: ParseState,
    scopes: ScopeStack,
    highlights: Highlights,
}

impl CodeHighlighter {
    pub(crate) fn new(resolver: Arc<dyn HighlightStyleResolver>) -> Self {
        #[cfg(test)]
        tests::CONSTRUCTED.with(|count| count.set(count.get() + 1));
        Self {
            resolver,
            blocks: Mutex::new(Vec::with_capacity(CACHED_BLOCKS)),
        }
    }

    /// Gap-free style runs over `code`, byte ranges into it, for a fence whose info string
    /// names `language`. An unknown or missing language gets none.
    pub(crate) fn highlight(
        &self,
        language: Option<&str>,
        code: &str,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(syntax) = language.and_then(find_syntax) else {
            return Vec::new();
        };
        let resumed = self.take_resumable(syntax, code);
        let (highlights, parsed) = parse(syntax, code, resumed);
        let styles = resolve_styles(&highlights, &(0..code.len()), self.resolver.as_ref());
        if let Some(parsed) = parsed {
            let mut blocks = self.blocks();
            blocks.insert(0, parsed);
            blocks.truncate(CACHED_BLOCKS);
        }
        styles
    }

    /// Removes and returns the cached block with the longest prefix that `code` in `syntax`
    /// starts with, if any.
    fn take_resumable(&self, syntax: &'static SyntaxReference, code: &str) -> Option<Parsed> {
        let mut blocks = self.blocks();
        let index = blocks
            .iter()
            .enumerate()
            .filter(|(_, parsed)| {
                std::ptr::eq(parsed.syntax, syntax) && code.starts_with(&parsed.prefix)
            })
            .max_by_key(|(_, parsed)| parsed.prefix.len())
            .map(|(index, _)| index)?;
        Some(blocks.remove(index))
    }

    fn blocks(&self) -> MutexGuard<'_, Vec<Parsed>> {
        // Every section under this lock is one `Vec` operation on whole entries, so a panic
        // while it is held leaves no entry half written and the entries stay valid.
        self.blocks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs syntect over `code` and keeps the spans that map to a highlight name, starting from
/// `resumed` when given, which must satisfy [`Parsed`]'s invariant for `syntax` and a prefix of
/// `code`. Returns the highlights and, when `code` has a line break, the state after its last.
fn parse(
    syntax: &'static SyntaxReference,
    code: &str,
    resumed: Option<Parsed>,
) -> (Highlights, Option<Parsed>) {
    let syntaxes = &*SYNTAXES;
    let checkpoint = code.rfind('\n').map_or(0, |index| index + 1);
    let (mut prefix, mut parser, mut scopes, mut highlights) = match resumed {
        Some(parsed) => (
            parsed.prefix,
            parsed.parser,
            parsed.scopes,
            parsed.highlights,
        ),
        None => (
            String::new(),
            ParseState::new(syntax),
            ScopeStack::new(),
            Highlights::new(),
        ),
    };
    let mut names = HashMap::<Scope, Option<&'static str>>::new();
    let mut offset = prefix.len();
    let mut at_checkpoint = None;

    let mut push = |range: Range<usize>, scopes: &ScopeStack, highlights: &mut Highlights| {
        if range.is_empty() {
            return;
        }
        // The innermost scope that names something wins, so the quotes of a
        // string — `punctuation.definition.string` inside `string` — color as
        // the string rather than as punctuation.
        let name = scopes
            .scopes
            .iter()
            .rev()
            .find_map(|scope| *names.entry(*scope).or_insert_with(|| semantic_name(*scope)));
        if let Some(name) = name {
            match highlights.last_mut() {
                Some((last, last_name)) if last.end == range.start && *last_name == name => {
                    last.end = range.end;
                }
                _ => highlights.push((range, name)),
            }
        }
    };

    for line in LinesWithEndings::from(&code[offset..]) {
        if offset == checkpoint {
            at_checkpoint = Some((parser.clone(), scopes.clone()));
        }
        // A line syntect cannot parse keeps the scopes it started with; the
        // next line starts over from them rather than losing the document.
        if let Ok(operations) = parser.parse_line(line, syntaxes) {
            let mut cursor = 0;
            for (index, operation) in operations {
                push(offset + cursor..offset + index, &scopes, &mut highlights);
                let _ = scopes.apply(&operation);
                cursor = index;
            }
            push(
                offset + cursor..offset + line.len(),
                &scopes,
                &mut highlights,
            );
        }
        offset += line.len();
    }
    if offset == checkpoint {
        at_checkpoint = Some((parser, scopes));
    }

    let parsed = at_checkpoint
        .filter(|_| checkpoint > 0)
        .map(|(parser, scopes)| {
            prefix.push_str(&code[prefix.len()..checkpoint]);
            Parsed {
                syntax,
                prefix,
                parser,
                scopes,
                highlights: highlights_before(&highlights, checkpoint),
            }
        });
    (highlights, parsed)
}

/// The highlights a parse had made when it reached `end`, a line break of the code that
/// `highlights` cover. A highlight never spans a line break except by joining a run that ends
/// at the line's end with an equal one starting the next, so cutting at `end` undoes exactly
/// what later lines added.
fn highlights_before(highlights: &Highlights, end: usize) -> Highlights {
    let kept = highlights.partition_point(|(range, _)| range.start < end);
    let mut before = highlights[..kept].to_vec();
    if let Some((last, _)) = before.last_mut() {
        last.end = last.end.min(end);
    }
    before
}

// Copied from gpui-component's `highlighter/language_name.rs`.

/// Built-in aliases for editing defaults when no exact grammar name is registered.
/// Availability of a parser does not change what a language name means.
fn language_name(name: &str) -> SharedString {
    let name = name.to_lowercase();
    match name.as_str() {
        "plain" => "text".into(),
        "plaintext" => "text".into(),
        "jsonc" => "json".into(),
        "sh" => "bash".into(),
        "c++" => "cpp".into(),
        "cs" => "csharp".into(),
        "scss" => "css".into(),
        "ex" => "elixir".into(),
        "js" => "javascript".into(),
        "kt" => "kotlin".into(),
        "kts" => "kotlin".into(),
        "ktm" => "kotlin".into(),
        "makefile" => "make".into(),
        "md" => "markdown".into(),
        "mdx" => "markdown".into(),
        "markdown-inline" => "markdown_inline".into(),
        "php3" => "php".into(),
        "php4" => "php".into(),
        "php5" => "php".into(),
        "phtml" => "php".into(),
        "protobuf" => "proto".into(),
        "py" => "python".into(),
        "rb" => "ruby".into(),
        "rs" => "rust".into(),
        "ts" => "typescript".into(),
        "yml" => "yaml".into(),
        "pyi" => "python".into(),
        _ => name.into(),
    }
}

// Copied from gpui-component's `highlighter/syntect_backend.rs`.

/// Deserializing the syntax set takes tens of milliseconds, so it happens once,
/// on the first highlight, and is shared by every highlighter after that.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Highlight names, ordered and non-overlapping.
type Highlights = Vec<(Range<usize>, &'static str)>;

/// The syntax for a code fence or editor language name.
///
/// Syntect matches a token against extensions and syntax names. Most of the
/// names the rest of the library uses are already one of those; the few that
/// are not are spelled here the way syntect knows them.
fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    let syntaxes = &*SYNTAXES;
    let canonical = language_name(language);
    let alias = match canonical.as_ref() {
        "text" => return None,
        "csharp" => "cs",
        "make" => "Makefile",
        "markdown_inline" => "md",
        "embedded_template" | "ejs" => "erb",
        other => other,
    };
    [language, canonical.as_ref(), alias]
        .into_iter()
        .find_map(|token| syntaxes.find_syntax_by_token(token))
        .filter(|syntax| syntax.name != "Plain Text")
}

/// The theme's highlight name for a TextMate scope, or `None` to let an
/// enclosing scope decide.
fn semantic_name(scope: Scope) -> Option<&'static str> {
    let scope = scope.build_string();
    let is = |prefix: &str| {
        scope == prefix
            || scope
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
    };

    let name = if is("punctuation.definition.string")
        || is("punctuation.definition.comment")
        || is("invalid")
        || is("meta")
        || is("source")
        || is("text")
    {
        // Delimiters belong to what they delimit; the rest are containers
        // with no color of their own.
        return None;
    } else if is("comment.block.documentation") || is("comment.line.documentation") {
        "comment.doc"
    } else if is("comment") {
        "comment"
    } else if is("constant.character.escape") {
        "string.escape"
    } else if is("string.regexp") {
        "string.regex"
    } else if is("string") {
        "string"
    } else if is("constant.numeric") {
        "number"
    } else if is("constant.language.boolean") {
        "boolean"
    } else if is("constant") || is("support.constant") || is("entity.name.constant") {
        "constant"
    } else if is("keyword.operator") {
        "operator"
    } else if is("keyword.control.import") || is("meta.preprocessor") {
        "preproc"
    } else if is("keyword") || is("storage.modifier") {
        "keyword"
    } else if is("storage.type") {
        // `fn`, `class` and `let` are declarations, `int` and `bool` are types.
        if [
            "class",
            "enum",
            "function",
            "impl",
            "interface",
            "module",
            "namespace",
            "struct",
            "trait",
            "type",
            "let",
            "var",
            "const",
        ]
        .iter()
        .any(|word| scope.contains(word))
        {
            "keyword"
        } else {
            "type"
        }
    } else if is("entity.name.function")
        || is("support.function")
        || is("variable.function")
        || is("meta.function-call")
    {
        "function"
    } else if is("entity.name.type")
        || is("entity.name.class")
        || is("entity.name.struct")
        || is("entity.name.enum")
        || is("entity.name.trait")
        || is("entity.name.interface")
        || is("entity.other.inherited-class")
        || is("support.type")
        || is("support.class")
    {
        "type"
    } else if is("entity.name.tag") {
        "tag"
    } else if is("entity.other.attribute-name") {
        "attribute"
    } else if is("entity.name.label") {
        "label"
    } else if is("entity.name.section") || is("markup.heading") {
        "title"
    } else if is("variable.language") {
        "variable.special"
    } else if is("variable.other.member")
        || is("variable.other.property")
        || is("support.variable.property")
        || is("meta.mapping.key")
    {
        "property"
    } else if is("variable") {
        "variable"
    } else if is("markup.bold") {
        "emphasis.strong"
    } else if is("markup.italic") {
        "emphasis"
    } else if is("markup.underline.link") {
        "link_uri"
    } else if is("markup.raw") {
        "text.literal"
    } else if is("markup.list") {
        "punctuation.list_marker"
    } else if is("punctuation.section") || is("punctuation.definition.block") {
        "punctuation.bracket"
    } else if is("punctuation.separator") || is("punctuation.terminator") {
        "punctuation.delimiter"
    } else if is("punctuation") {
        "punctuation"
    } else {
        return None;
    };
    Some(name)
}

/// Turns the highlights overlapping `range` into gap-free style runs.
///
/// `highlights` is ordered and non-overlapping, so the first candidate is found
/// by binary search instead of scanning the whole document on every frame.
fn resolve_styles(
    highlights: &[(Range<usize>, &'static str)],
    range: &Range<usize>,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let first = highlights.partition_point(|(highlight, _)| highlight.end <= range.start);
    let mut runs = Vec::new();
    let mut cursor = range.start;

    for (highlight, name) in &highlights[first..] {
        if highlight.start >= range.end {
            break;
        }
        let start = highlight.start.max(range.start);
        let end = highlight.end.min(range.end);
        if start >= end || end <= cursor {
            continue;
        }
        if cursor < start {
            runs.push((cursor..start, HighlightStyle::default()));
        }
        runs.push((start..end, resolver.style(name).unwrap_or_default()));
        cursor = end;
    }

    if cursor < range.end {
        runs.push((cursor..range.end, HighlightStyle::default()));
    }
    runs
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::TestAppContext;
    use gpui_component::highlighter::HighlightTheme;

    use super::*;

    thread_local! {
        /// How many highlighters this thread has built.
        pub(super) static CONSTRUCTED: Cell<usize> = const { Cell::new(0) };
    }

    fn constructed() -> usize {
        CONSTRUCTED.with(Cell::get)
    }

    #[gpui::test]
    fn every_theme_change_reinstalls_the_highlighter(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install_for_theme(cx);
        });
        // Read once the update has flushed: the toolkit's `init` defers a theme edit of its own.
        let installed = constructed();

        cx.update(|cx| Theme::update(cx, |theme| theme.font_size += gpui::px(1.)));

        assert_eq!(
            constructed(),
            installed + 1,
            "the change reinstalled the highlighter the toolkit replaced"
        );
    }

    fn names(language: &str, code: &str) -> Vec<(&'static str, String)> {
        let syntax = find_syntax(language).expect("a known language");
        parse(syntax, code, None)
            .0
            .into_iter()
            .map(|(range, name)| (name, code[range].to_owned()))
            .collect()
    }

    /// A highlight name and the text it covers.
    type NamedText<'a> = (&'a str, &'a str);

    fn has(names: &[(&'static str, String)], name: &str, text: &str) -> bool {
        names.iter().any(|(n, t)| *n == name && t == text)
    }

    #[test]
    fn tagged_fences_get_the_toolkits_highlight_names() {
        let cases: [(&str, &str, &[NamedText]); 7] = [
            (
                "rust",
                "fn main() { let x = 42; }\n",
                &[("keyword", "fn"), ("function", "main"), ("number", "42")],
            ),
            (
                "py",
                "def f():\n    return \"s\"  # done\n",
                &[("keyword", "def"), ("function", "f"), ("string", "\"s\"")],
            ),
            (
                "js",
                "function f() { return 'a'; }\n",
                &[("keyword", "return"), ("function", "f"), ("string", "'a'")],
            ),
            ("ts", "const n: number = 1;\n", &[("number", "1")]),
            ("sh", "echo \"hi\"\n", &[("string", "\"hi\"")]),
            (
                "json",
                "{\"a\": 1}\n",
                &[("string", "\"a\""), ("number", "1")],
            ),
            (
                "c++",
                "int main() { return 0; }\n",
                // The toolkit's `storage.type` rule looks for "type" in the scope, which every
                // `storage.type` scope contains, so `int` is a keyword there too.
                &[("keyword", "int"), ("keyword", "return"), ("number", "0")],
            ),
        ];
        for (language, code, expected) in cases {
            let names = names(language, code);
            for (name, text) in expected {
                assert!(
                    has(&names, name, text),
                    "{language}: no {name} `{text}` in {names:?}"
                );
            }
        }
    }

    #[test]
    fn an_unknown_or_missing_language_gets_no_highlights() {
        let highlighter = CodeHighlighter::new(HighlightTheme::default_dark());
        assert!(
            highlighter
                .highlight(Some("no-such-language"), "fn main() {}\n")
                .is_empty()
        );
        assert!(highlighter.highlight(None, "fn main() {}\n").is_empty());
        assert!(
            highlighter
                .highlight(Some("text"), "fn main() {}\n")
                .is_empty()
        );
    }

    #[test]
    fn gpui_component_resolves_to_the_copied_gpui_kit_revision() {
        let lock = include_str!("../../../Cargo.lock");
        // `lines` also ends a line at "\r\n", which a CRLF checkout has.
        let mut lines = lock.lines();
        let source = lines
            .find(|line| *line == "name = \"gpui-component\"")
            .and_then(|_| lines.nth(1));
        assert_eq!(
            source,
            Some(
                "source = \"git+https://github.com/longbridge/gpui-kit?rev=38686fcff7d9c1224bfe327c2cf4c4c9d9bd337f#38686fcff7d9c1224bfe327c2cf4c4c9d9bd337f\""
            ),
            "gpui-component no longer resolves to the gpui-kit revision this module copies: copy \
             the language lookup and scope mapping from the new source into this module, then \
             update this source"
        );
    }

    const GROWN_RUST: &str = "/* a comment opened early\n   and closed later */\nfn main() {\n    let s = \"a string\nthat spans lines\";\n    let r = r#\"raw\n\"#;\n    let n = 42; // done\n}\n";

    fn fresh(language: &str, code: &str) -> Vec<(Range<usize>, HighlightStyle)> {
        CodeHighlighter::new(HighlightTheme::default_dark()).highlight(Some(language), code)
    }

    #[test]
    fn a_block_grown_in_appends_highlights_like_a_fresh_block() {
        let line_ends: Vec<usize> = GROWN_RUST.match_indices('\n').map(|(i, _)| i + 1).collect();
        for step in [1, 7] {
            let ends = (step..GROWN_RUST.len())
                .step_by(step)
                .chain([GROWN_RUST.len()]);
            assert_grows_like_fresh(ends.collect());
        }
        assert_grows_like_fresh(line_ends);
    }

    /// Highlights `GROWN_RUST` cut at each of `ends` in turn with one highlighter, checking each
    /// against a fresh highlighter.
    fn assert_grows_like_fresh(ends: Vec<usize>) {
        let highlighter = CodeHighlighter::new(HighlightTheme::default_dark());
        for end in ends {
            let code = &GROWN_RUST[..end];
            assert_eq!(
                highlighter.highlight(Some("rust"), code),
                fresh("rust", code),
                "after an append ending at {end}: {code:?}"
            );
        }
    }

    #[test]
    fn a_grown_block_resumes_after_the_last_line_it_already_highlighted() {
        let highlighter = CodeHighlighter::new(HighlightTheme::default_dark());
        let syntax = find_syntax("rust").expect("rust has a syntax");
        highlighter.highlight(Some("rust"), "fn a() {}\nfn b");
        let resumed = highlighter.take_resumable(syntax, "fn a() {}\nfn b() {}\n");
        assert_eq!(
            resumed.map(|parsed| parsed.prefix),
            Some("fn a() {}\n".to_owned())
        );
        assert!(
            highlighter.take_resumable(syntax, "fn x() {}\n").is_none(),
            "a block that does not start with what was highlighted does not resume"
        );
    }

    #[test]
    fn blocks_that_are_not_appends_highlight_like_fresh_blocks() {
        let highlighter = CodeHighlighter::new(HighlightTheme::default_dark());
        let first = "fn first() {\n    let a = 1;\n}\n";
        let second = "/* unclosed\nfn second() {}\n";
        for code in [
            first,
            second,
            first,
            "fn first() {\n    let a = \"1;\n}\n",
            "fn first() {\n    let a",
            "fn first() {\n    let b = 2;\n",
            "fn first() {\n",
            "",
        ] {
            assert_eq!(
                highlighter.highlight(Some("rust"), code),
                fresh("rust", code),
                "{code:?}"
            );
        }
        highlighter.highlight(Some("python"), "# note\n");
        let rust = "# note\nfn a() {}\n";
        assert_eq!(
            highlighter.highlight(Some("rust"), rust),
            fresh("rust", rust)
        );
    }

    #[test]
    fn the_cache_keeps_only_the_most_recent_blocks() {
        let highlighter = CodeHighlighter::new(HighlightTheme::default_dark());
        let syntax = find_syntax("rust").expect("rust has a syntax");
        let blocks: Vec<String> = (0..CACHED_BLOCKS + 2)
            .map(|i| format!("fn f{i}() {{}}\n"))
            .collect();
        for block in &blocks {
            highlighter.highlight(Some("rust"), block);
        }
        assert!(highlighter.take_resumable(syntax, &blocks[0]).is_none());
        assert!(
            highlighter
                .take_resumable(syntax, &blocks[blocks.len() - 1])
                .is_some()
        );
        assert!(highlighter.blocks.lock().expect("cache lock").len() <= CACHED_BLOCKS);
    }

    // The tests below are copied from gpui-component's `highlighter/syntect_backend.rs`, so
    // this copy is held to the toolkit's own expectations.

    #[test]
    fn common_fence_names_find_a_syntax() {
        for language in [
            "rust",
            "rs",
            "toml",
            "typescript",
            "ts",
            "tsx",
            "javascript",
            "js",
            "python",
            "py",
            "bash",
            "sh",
            "yaml",
            "yml",
            "json",
            "jsonc",
            "markdown",
            "md",
            "go",
            "c",
            "cpp",
            "csharp",
            "java",
            "kotlin",
            "swift",
            "ruby",
            "html",
            "css",
            "sql",
            "diff",
            "make",
            "dockerfile",
            "zig",
            "lua",
            "php",
        ] {
            assert!(
                find_syntax(language).is_some(),
                "`{language}` has no syntax"
            );
        }
        assert!(
            find_syntax("text").is_none(),
            "plain text is not highlighted"
        );
        assert!(find_syntax("no-such-language").is_none());
    }

    #[test]
    fn scopes_map_onto_the_themes_highlight_names() {
        let toml = names(
            "toml",
            "[package]\nname = \"demo\" # the name\nversion = 1\n",
        );
        assert!(
            toml.contains(&("string", "\"demo\"".to_owned())),
            "{toml:?}"
        );
        assert!(
            toml.iter()
                .any(|(name, text)| *name == "comment" && text.contains("the name"))
        );
        assert!(toml.contains(&("number", "1".to_owned())), "{toml:?}");

        let rust = names("rust", "fn main() { let x = 42; }\n");
        assert!(rust.contains(&("keyword", "fn".to_owned())), "{rust:?}");
        assert!(rust.contains(&("function", "main".to_owned())), "{rust:?}");
        assert!(rust.contains(&("number", "42".to_owned())), "{rust:?}");
    }

    #[test]
    fn style_runs_cover_the_range_without_gaps() {
        struct Named;
        impl HighlightStyleResolver for Named {
            fn style(&self, _: &str) -> Option<HighlightStyle> {
                Some(HighlightStyle::default())
            }
        }
        let runs = resolve_styles(&[(2..4, "keyword"), (6..8, "string")], &(0..10), &Named);
        let ranges: Vec<_> = runs.into_iter().map(|(range, _)| range).collect();
        assert_eq!(ranges, vec![0..2, 2..4, 4..6, 6..8, 8..10]);
    }
}
