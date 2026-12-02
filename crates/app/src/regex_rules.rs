//! The regex rule store: the one ordered list of rules in the database.

use adamantine_core::regex_rules::{
    CompiledRule, RegexRule, SkipReason, StoredRegexRule, compile_rules,
};
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

/// The rules in their order. Returns a database error if the rows cannot be read.
pub fn list(db: &Database) -> Result<Vec<StoredRegexRule>> {
    db.list_regex_rules()
}

/// The rules in their order without their UUIDs, as compiling and applying them takes them.
pub fn rules(db: &Database) -> Result<Vec<RegexRule>> {
    Ok(list(db)?.into_iter().map(|stored| stored.rule).collect())
}

/// Stores `rule` under a new UUID after the last rule and returns the UUID.
pub fn create(db: &Database, rule: &RegexRule) -> Result<Uuid> {
    let id = Uuid::new_v4();
    db.append_regex_rule(id, rule)?;
    Ok(id)
}

/// Replaces every field of the rule, which keeps its place. Returns `RegexRuleNotFound`.
pub fn update(db: &Database, id: Uuid, rule: &RegexRule) -> Result<()> {
    db.update_regex_rule(id, rule)
}

/// Stores a disabled copy of the rule, named its name followed by " copy", directly below it and
/// returns the copy's UUID. Returns `RegexRuleNotFound`.
pub fn duplicate(db: &mut Database, id: Uuid) -> Result<Uuid> {
    let copy = Uuid::new_v4();
    db.duplicate_regex_rule(id, copy)?;
    Ok(copy)
}

/// Moves the rule to `index` of the list, counting from 0. Returns `RegexRuleNotFound`, or
/// `RegexRuleIndexOutOfRange` for an index past the last rule.
pub fn move_to(db: &mut Database, id: Uuid, index: usize) -> Result<()> {
    db.move_regex_rule(id, index)
}

/// Turns the rule on or off, its toggle. Returns `RegexRuleNotFound`.
pub fn set_enabled(db: &Database, id: Uuid, enabled: bool) -> Result<()> {
    db.set_regex_rule_enabled(id, enabled)
}

/// Returns `RegexRuleNotFound`.
pub fn delete(db: &Database, id: Uuid) -> Result<()> {
    db.delete_regex_rule(id)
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
    use adamantine_storage::DbError;
    use tempfile::TempDir;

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
        list(db)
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
            list(&db).unwrap(),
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
    fn an_update_replaces_the_fields_and_keeps_the_place() {
        let (_dir, db) = database();
        let [_, b, _] = store_three(&db);
        let edited = RegexRule {
            scopes: BTreeSet::from([Scope::Export]),
            targets: BTreeSet::new(),
            enabled: false,
            ..rule("edited")
        };

        update(&db, b, &edited).unwrap();

        assert_eq!(
            list(&db).unwrap()[1],
            StoredRegexRule {
                id: b,
                rule: edited
            }
        );
        assert_eq!(names(&db), ["a", "edited", "c"]);
    }

    #[test]
    fn a_duplicate_is_a_disabled_copy_named_as_a_copy_inserted_below_its_source() {
        let (_dir, db) = database();
        let [a, _, _] = store_three(&db);
        let mut db = db;

        let copy = duplicate(&mut db, a).unwrap();

        let listed = list(&db).unwrap();
        assert_eq!(
            listed[1],
            StoredRegexRule {
                id: copy,
                rule: RegexRule {
                    name: "a copy".to_owned(),
                    enabled: false,
                    ..rule("a")
                },
            }
        );
        assert_ne!(copy, a);
        assert_eq!(names(&db), ["a", "a copy", "b", "c"]);
        assert!(listed[0].rule.enabled, "the source stays enabled");
    }

    #[test]
    fn moving_a_rule_puts_it_at_the_index_asked_for() {
        let (_dir, db) = database();
        let [a, _, c] = store_three(&db);
        let mut db = db;

        move_to(&mut db, c, 0).unwrap();
        assert_eq!(names(&db), ["c", "a", "b"]);
        move_to(&mut db, c, 2).unwrap();
        assert_eq!(names(&db), ["a", "b", "c"]);
        move_to(&mut db, a, 1).unwrap();
        assert_eq!(names(&db), ["b", "a", "c"]);
        move_to(&mut db, a, 1).unwrap();
        assert_eq!(names(&db), ["b", "a", "c"]);
    }

    #[test]
    fn a_move_past_the_last_place_is_refused_and_changes_nothing() {
        let (_dir, db) = database();
        let [a, _, _] = store_three(&db);
        let mut db = db;

        let error = move_to(&mut db, a, 3).unwrap_err();

        assert!(
            matches!(
                error,
                DbError::RegexRuleIndexOutOfRange { index: 3, len: 3 }
            ),
            "{error:?}"
        );
        assert_eq!(names(&db), ["a", "b", "c"]);
    }

    #[test]
    fn a_toggle_sets_only_the_enabled_flag() {
        let (_dir, db) = database();
        let [_, b, _] = store_three(&db);

        set_enabled(&db, b, false).unwrap();
        assert_eq!(
            rules(&db).unwrap()[1],
            RegexRule {
                enabled: false,
                ..rule("b")
            }
        );
        set_enabled(&db, b, true).unwrap();
        assert_eq!(rules(&db).unwrap()[1], rule("b"));
    }

    #[test]
    fn a_deleted_rule_leaves_the_others_in_order_and_new_ones_go_last() {
        let (_dir, db) = database();
        let [_, b, _] = store_three(&db);

        delete(&db, b).unwrap();
        create(&db, &rule("d")).unwrap();

        assert_eq!(names(&db), ["a", "c", "d"]);
    }

    #[test]
    fn every_operation_on_a_missing_rule_is_refused_as_not_found() {
        let (_dir, mut db) = database();
        store_three(&db);
        let missing = Uuid::new_v4();
        let not_found = |result: std::result::Result<(), DbError>| {
            assert!(
                matches!(result, Err(DbError::RegexRuleNotFound { id }) if id == missing),
                "{result:?}"
            );
        };

        not_found(update(&db, missing, &rule("x")));
        not_found(set_enabled(&db, missing, false));
        not_found(delete(&db, missing));
        not_found(move_to(&mut db, missing, 0));
        not_found(duplicate(&mut db, missing).map(drop));
        assert_eq!(names(&db), ["a", "b", "c"]);
    }
}
