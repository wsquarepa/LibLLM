//! User-defined regex find/replace rules applied at four pipeline points:
//! display, prompt_send, prompt_recv, export. Rules form one global ordered
//! list; each call to `apply` filters by scope and target.

use std::borrow::Cow;
use std::collections::BTreeSet;

use regex::Regex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::files::is_snapshot;
use crate::session::Role;
use crate::text::error_chain;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Display,
    PromptSend,
    PromptRecv,
    Export,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    User,
    Assistant,
    System,
    Summary,
}

impl Target {
    pub fn from_role(role: Role) -> Self {
        match role {
            Role::User => Self::User,
            Role::Assistant => Self::Assistant,
            Role::System => Self::System,
            Role::Summary => Self::Summary,
        }
    }
}

fn default_enabled() -> bool {
    true
}

/// A rule's fields. Whether its pattern compiles is worked out from the pattern each time the
/// rules are compiled, never stored. A rule with no scope or no target never applies.
///
/// Deserializes from a 3.x `[[regex]]` entry of `config.toml`, which is read only to import it
/// into the database: a missing `enabled` means enabled, and other keys, such as 3.x's
/// `compile_error`, are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RegexRule {
    pub name: String,
    pub pattern: String,
    pub replacement: String,
    #[serde(default, rename = "scope")]
    pub scopes: BTreeSet<Scope>,
    #[serde(default, rename = "target")]
    pub targets: BTreeSet<Target>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl RegexRule {
    /// Why the pattern does not compile, or `None` when it does.
    pub fn pattern_error(&self) -> Option<regex::Error> {
        Regex::new(&self.pattern).err()
    }
}

/// A rule as the database holds it, under the UUID that names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRegexRule {
    pub id: Uuid,
    pub rule: RegexRule,
}

#[derive(Debug)]
pub struct CompiledRule {
    pub rule: RegexRule,
    pub re: Regex,
}

/// Compiles the enabled rules whose pattern compiles, in order. A disabled rule and a pattern
/// that does not compile are each skipped and logged.
pub fn compile_rules(rules: &[RegexRule]) -> Vec<CompiledRule> {
    let mut compiled = Vec::new();
    for rule in rules {
        if !rule.enabled {
            tracing::debug!(
                rule = %rule.name,
                result = "skipped",
                reason = "disabled",
                "regex.compile",
            );
            continue;
        }
        match Regex::new(&rule.pattern) {
            Ok(re) => compiled.push(CompiledRule {
                rule: rule.clone(),
                re,
            }),
            Err(err) => {
                tracing::warn!(
                    rule = %rule.name,
                    pattern = %rule.pattern,
                    result = "skipped",
                    reason = "invalid_pattern",
                    error = %error_chain(&err),
                    "regex.compile",
                );
            }
        }
    }
    compiled
}

/// Yields compiled rules for `scope` and `role` in list order. The caller evaluates the patterns.
///
/// A file snapshot (a system message [`is_snapshot`] accepts) is exempt at every
/// scope. Its delimiter lines were validated when the file was attached, and a rule could turn
/// its content into a delimiter line or forge one.
pub fn applicable_rules<'a>(
    rules: &'a [CompiledRule],
    scope: Scope,
    role: Role,
    text: &str,
) -> impl Iterator<Item = &'a CompiledRule> + use<'a> {
    let rules = if !rules.is_empty() && role == Role::System && is_snapshot(text) {
        &[]
    } else {
        rules
    };
    let target = Target::from_role(role);
    rules.iter().filter(move |compiled| {
        compiled.rule.scopes.contains(&scope) && compiled.rule.targets.contains(&target)
    })
}

/// Applies the rules yielded by [`applicable_rules`], top-to-bottom.
/// Each rule sees the previous rule's output. Returns `Cow::Borrowed` on the
/// no-rule-fired path so callers pay zero copy cost when no rule matches.
pub fn apply<'a>(rules: &[CompiledRule], scope: Scope, role: Role, text: &'a str) -> Cow<'a, str> {
    let mut current: Cow<'a, str> = Cow::Borrowed(text);
    for cr in applicable_rules(rules, scope, role, text) {
        let replaced = cr.re.replace_all(&current, cr.rule.replacement.as_str());
        if let Cow::Owned(s) = replaced {
            current = Cow::Owned(s);
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::files::build_snapshot_body;

    #[test]
    fn config_with_no_regex_table_parses_to_empty() {
        let toml_str = r#"api_url = "http://localhost:5001/v1""#;
        let cfg: Config = toml::from_str(toml_str).unwrap();
        assert!(cfg.regex.is_empty());
    }

    fn rule(pattern: &str, replacement: &str, scopes: &[Scope], targets: &[Target]) -> RegexRule {
        RegexRule {
            name: "test".to_owned(),
            pattern: pattern.to_owned(),
            replacement: replacement.to_owned(),
            scopes: scopes.iter().copied().collect(),
            targets: targets.iter().copied().collect(),
            enabled: true,
        }
    }

    #[test]
    fn only_a_pattern_that_does_not_compile_has_a_pattern_error() {
        let valid = rule("(a|b)+", "", &[], &[]);
        let invalid = rule("(unclosed", "", &[], &[]);

        assert!(valid.pattern_error().is_none());
        assert!(
            invalid
                .pattern_error()
                .is_some_and(|error| error.to_string().contains("unclosed group")),
            "{:?}",
            invalid.pattern_error()
        );
    }

    #[test]
    fn applicable_rules_keep_list_order_and_filter_by_scope_and_role() {
        let rules = compile_rules(&[
            rule("z", "", &[Scope::Display], &[Target::Assistant]),
            rule(
                "wrong scope",
                "",
                &[Scope::PromptRecv],
                &[Target::Assistant],
            ),
            rule("wrong role", "", &[Scope::Display], &[Target::User]),
            rule("a", "", &[Scope::Display], &[Target::Assistant]),
        ]);

        let patterns: Vec<_> = applicable_rules(&rules, Scope::Display, Role::Assistant, "hello")
            .map(|compiled| compiled.re.as_str())
            .collect();

        assert_eq!(patterns, ["z", "a"]);
    }

    #[test]
    fn no_rules_apply_to_file_snapshots_at_any_scope() {
        let scopes = [
            Scope::Display,
            Scope::PromptSend,
            Scope::PromptRecv,
            Scope::Export,
        ];
        let rules = compile_rules(&[rule("colour", "color", &scopes, &[Target::System])]);
        let snapshot = build_snapshot_body("notes.txt", "the colour chart");

        for scope in scopes {
            assert!(
                applicable_rules(&rules, scope, Role::System, &snapshot)
                    .next()
                    .is_none()
            );
            assert_eq!(
                applicable_rules(&rules, scope, Role::System, "the colour chart").count(),
                1
            );
        }
    }

    #[test]
    fn apply_returns_borrowed_on_empty_rules() {
        let rules: Vec<CompiledRule> = Vec::new();
        let out = apply(&rules, Scope::Display, Role::Assistant, "hello");
        assert!(matches!(out, Cow::Borrowed("hello")));
    }

    #[test]
    fn apply_returns_borrowed_on_no_match() {
        let rules = compile_rules(&[rule("zzz", "yyy", &[Scope::Display], &[Target::Assistant])]);
        let out = apply(&rules, Scope::Display, Role::Assistant, "hello");
        assert!(matches!(out, Cow::Borrowed("hello")));
    }

    #[test]
    fn apply_runs_top_to_bottom() {
        let rules = compile_rules(&[
            rule("a", "b", &[Scope::Display], &[Target::Assistant]),
            rule("b", "c", &[Scope::Display], &[Target::Assistant]),
        ]);
        let out = apply(&rules, Scope::Display, Role::Assistant, "a");
        assert_eq!(out, "c");
    }

    #[test]
    fn apply_skips_non_matching_scope() {
        let rules = compile_rules(&[rule("a", "b", &[Scope::PromptSend], &[Target::Assistant])]);
        let out = apply(&rules, Scope::Display, Role::Assistant, "a");
        assert_eq!(out, "a");
    }

    #[test]
    fn apply_skips_non_matching_target() {
        let rules = compile_rules(&[rule("a", "b", &[Scope::Display], &[Target::User])]);
        let out = apply(&rules, Scope::Display, Role::Assistant, "a");
        assert_eq!(out, "a");
    }

    #[test]
    fn apply_skips_disabled_rules() {
        let mut r = rule("a", "b", &[Scope::Display], &[Target::Assistant]);
        r.enabled = false;
        let rules = compile_rules(&[r]);
        let out = apply(&rules, Scope::Display, Role::Assistant, "a");
        assert_eq!(out, "a");
    }

    #[test]
    fn apply_resolves_numbered_capture_group() {
        let rules = compile_rules(&[rule(
            r"\[OOC: (.*?)\]",
            "«$1»",
            &[Scope::Display],
            &[Target::User],
        )]);
        let out = apply(&rules, Scope::Display, Role::User, "hey [OOC: brb 5min]");
        assert_eq!(out, "hey «brb 5min»");
    }

    #[test]
    fn apply_one_rule_multiple_scopes() {
        let rules = compile_rules(&[rule(
            "a",
            "b",
            &[Scope::Display, Scope::Export],
            &[Target::Assistant],
        )]);
        assert_eq!(apply(&rules, Scope::Display, Role::Assistant, "a"), "b");
        assert_eq!(apply(&rules, Scope::Export, Role::Assistant, "a"), "b");
        assert_eq!(apply(&rules, Scope::PromptSend, Role::Assistant, "a"), "a");
    }

    #[test]
    fn compile_rules_skips_invalid_pattern() {
        let bad = rule("(unclosed", "x", &[Scope::Display], &[Target::Assistant]);
        let rules = compile_rules(&[bad]);
        assert!(rules.is_empty());
    }

    #[test]
    fn a_3x_entry_reads_with_enabled_by_default_and_its_compile_error_dropped() {
        let cfg: Config = toml::from_str(
            r#"
            [[regex]]
            name = "first"
            pattern = "(unclosed"
            replacement = "x"
            scope = ["export", "display", "display"]
            target = ["assistant"]
            compile_error = "unclosed group"

            [[regex]]
            name = "second"
            pattern = "a"
            replacement = "b"
            enabled = false
            "#,
        )
        .unwrap();

        assert_eq!(
            cfg.regex,
            [
                RegexRule {
                    name: "first".to_owned(),
                    pattern: "(unclosed".to_owned(),
                    replacement: "x".to_owned(),
                    scopes: BTreeSet::from([Scope::Display, Scope::Export]),
                    targets: BTreeSet::from([Target::Assistant]),
                    enabled: true,
                },
                RegexRule {
                    name: "second".to_owned(),
                    pattern: "a".to_owned(),
                    replacement: "b".to_owned(),
                    scopes: BTreeSet::new(),
                    targets: BTreeSet::new(),
                    enabled: false,
                },
            ]
        );
    }

    #[test]
    fn a_config_is_written_without_its_regex_rules() {
        let cfg = Config {
            regex: vec![rule("x", "y", &[Scope::Display], &[Target::Assistant])],
            ..Config::default()
        };

        let written = toml::to_string_pretty(&cfg).unwrap();

        assert!(!written.contains("regex"), "{written}");
    }
}
