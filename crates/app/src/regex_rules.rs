//! The regex rule store: the one ordered list of rules in the database.

use adamantine_core::regex_rules::{CompiledRule, RegexRule, SkipReason, compile_rules};
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

/// The rules in their order without their UUIDs, as compiling and applying them takes them.
pub fn rules(db: &Database) -> Result<Vec<RegexRule>> {
    Ok(db
        .list_regex_rules()?
        .into_iter()
        .map(|stored| stored.rule)
        .collect())
}

/// Stores `rule` under a new UUID after the last rule and returns the UUID.
pub fn create(db: &Database, rule: &RegexRule) -> Result<Uuid> {
    let id = Uuid::new_v4();
    db.append_regex_rule(id, rule)?;
    Ok(id)
}

/// Stores a disabled copy of the rule, named its name followed by " (copy)", directly below it and
/// returns the copy's UUID. Returns `RegexRuleNotFound`.
pub fn duplicate(db: &mut Database, id: Uuid) -> Result<Uuid> {
    let copy = Uuid::new_v4();
    db.duplicate_regex_rule(id, copy)?;
    Ok(copy)
}

/// Compiles `rules` as [`compile_rules`] does and logs each rule it leaves out by its place in
/// the list counting from 1, the number the Library shows.
///
/// A rule's name, pattern and compile error (which quotes the pattern) are user content from the
/// database, so a skip logs only the rule's place.
pub(crate) fn compile(rules: &[RegexRule]) -> Vec<CompiledRule> {
    let result = compile_rules(rules);
    for skipped in &result.skipped {
        let position = skipped.position + 1;
        match skipped.reason {
            SkipReason::Disabled => tracing::debug!(
                position,
                result = "skipped",
                reason = "disabled",
                "regex.compile",
            ),
            SkipReason::InvalidPattern => tracing::warn!(
                position,
                result = "skipped",
                reason = "invalid_pattern",
                "regex.compile",
            ),
        }
    }
    result.compiled
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_core::regex_rules::{Scope, Target};
    use tempfile::TempDir;

    use adamantine_core::regex_rules::StoredRegexRule;

    use super::*;

    fn database() -> (TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        (dir, db)
    }

    fn rule(name: &str) -> RegexRule {
        RegexRule {
            name: name.to_owned(),
            pattern: format!("{name}-pattern"),
            replacement: format!("{name}-replacement"),
            scopes: BTreeSet::from([Scope::Display, Scope::PromptRecv]),
            targets: BTreeSet::from([Target::Assistant, Target::User]),
            enabled: true,
        }
    }

    fn names(db: &Database) -> Vec<String> {
        db.list_regex_rules()
            .unwrap()
            .into_iter()
            .map(|stored| stored.rule.name)
            .collect()
    }

    fn store_three(db: &Database) -> [Uuid; 3] {
        ["a", "b", "c"].map(|name| create(db, &rule(name)).unwrap())
    }

    #[test]
    fn created_rules_are_listed_in_the_order_they_were_made_with_every_field() {
        let (_dir, db) = database();
        let mut invalid = rule("broken");
        invalid.pattern = "(unclosed".to_owned();
        invalid.enabled = false;

        let first = create(&db, &rule("first")).unwrap();
        let second = create(&db, &invalid).unwrap();

        assert_eq!(
            db.list_regex_rules().unwrap(),
            [
                StoredRegexRule {
                    id: first,
                    rule: rule("first"),
                },
                StoredRegexRule {
                    id: second,
                    rule: invalid.clone(),
                },
            ]
        );
        assert_eq!(rules(&db).unwrap(), [rule("first"), invalid]);
    }

    #[test]
    fn a_duplicate_is_a_disabled_copy_named_as_a_copy_inserted_below_its_source() {
        let (_dir, db) = database();
        let [a, _, _] = store_three(&db);
        let mut db = db;

        let copy = duplicate(&mut db, a).unwrap();

        let listed = db.list_regex_rules().unwrap();
        assert_eq!(
            listed[1],
            StoredRegexRule {
                id: copy,
                rule: RegexRule {
                    name: "a (copy)".to_owned(),
                    enabled: false,
                    ..rule("a")
                },
            }
        );
        assert_ne!(copy, a);
        assert_eq!(names(&db), ["a", "a (copy)", "b", "c"]);
        assert!(listed[0].rule.enabled, "the source stays enabled");
    }
}
