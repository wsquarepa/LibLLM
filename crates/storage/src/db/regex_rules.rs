//! Regex rule rows: one list, ordered by `position`.
//!
//! Positions are distinct but need not be contiguous: a delete leaves a gap, and every write that
//! places a rule among the others rewrites all positions from 0 in one transaction.

use adamantine_core::redact::JsonError;
use adamantine_core::regex_rules::{RegexRule, StoredRegexRule};
use rusqlite::{Connection, Row, TransactionBehavior, params, types::Type};
use uuid::Uuid;

use super::{Database, read_uuid};
use crate::error::{DbError, Result, query_error};

const SELECT_RULE: &str = "SELECT id, name, pattern, replacement, scopes, targets, enabled
                           FROM regex_rules";

fn json_column_error(index: usize, source: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(JsonError::from(source)))
}

/// `scopes` and `targets` hold the JSON array of their names.
fn read_rule(row: &Row<'_>) -> rusqlite::Result<StoredRegexRule> {
    let scopes: String = row.get(4)?;
    let targets: String = row.get(5)?;
    Ok(StoredRegexRule {
        id: read_uuid(row, 0)?,
        rule: RegexRule {
            name: row.get(1)?,
            pattern: row.get(2)?,
            replacement: row.get(3)?,
            scopes: serde_json::from_str(&scopes).map_err(|source| json_column_error(4, source))?,
            targets: serde_json::from_str(&targets)
                .map_err(|source| json_column_error(5, source))?,
            enabled: row.get(6)?,
        },
    })
}

/// The JSON forms of the rule's scopes and targets.
fn encode_sets(id: Uuid, rule: &RegexRule) -> Result<(String, String)> {
    let encode = |set: serde_json::Result<String>, field: &str| {
        set.map_err(|source| DbError::Json {
            context: format!("failed to encode the {field} of regex rule {id}"),
            source: source.into(),
        })
    };
    Ok((
        encode(serde_json::to_string(&rule.scopes), "scopes")?,
        encode(serde_json::to_string(&rule.targets), "targets")?,
    ))
}

fn write_error(id: Uuid, operation: &str) -> impl Fn(rusqlite::Error) -> DbError {
    query_error(format!("failed to {operation} regex rule {id}"))
}

fn require_rule(changed: usize, id: Uuid) -> Result<()> {
    if changed == 0 {
        return Err(DbError::RegexRuleNotFound { id });
    }
    Ok(())
}

/// Inserts the rule `id` at `position`, or after the last rule when `position` is `None`.
pub(super) fn insert(
    conn: &Connection,
    id: Uuid,
    position: Option<i64>,
    rule: &RegexRule,
) -> Result<()> {
    let (scopes, targets) = encode_sets(id, rule)?;
    conn.execute(
        "INSERT INTO regex_rules
             (id, position, name, pattern, replacement, scopes, targets, enabled)
         VALUES (?1, COALESCE(?2, (SELECT COALESCE(MAX(position) + 1, 0) FROM regex_rules)),
                 ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.to_string(),
            position,
            rule.name,
            rule.pattern,
            rule.replacement,
            scopes,
            targets,
            rule.enabled,
        ],
    )
    .map_err(write_error(id, "insert"))?;
    Ok(())
}

fn ordered_ids(conn: &Connection) -> Result<Vec<Uuid>> {
    let mut statement = conn.prepare("SELECT id FROM regex_rules ORDER BY position")?;
    Ok(statement
        .query_map([], |row| read_uuid(row, 0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn index_of(ids: &[Uuid], id: Uuid) -> Result<usize> {
    ids.iter()
        .position(|candidate| *candidate == id)
        .ok_or(DbError::RegexRuleNotFound { id })
}

/// Numbers the rules 0, 1, 2... in the order of `ids`, which names every rule. The positions
/// are first moved out of the way, below zero, so no two rows share one at any step.
fn rewrite_positions(conn: &Connection, ids: &[Uuid]) -> Result<()> {
    let failed = query_error("failed to rewrite the regex rule positions");
    conn.execute("UPDATE regex_rules SET position = -1 - position", [])
        .map_err(&failed)?;
    for (position, id) in (0_i64..).zip(ids) {
        conn.execute(
            "UPDATE regex_rules SET position = ?1 WHERE id = ?2",
            params![position, id.to_string()],
        )
        .map_err(&failed)?;
    }
    Ok(())
}

impl Database {
    /// The regex rules in their order.
    pub fn list_regex_rules(&self) -> Result<Vec<StoredRegexRule>> {
        let mut statement = self
            .conn
            .prepare(&format!("{SELECT_RULE} ORDER BY position"))?;
        Ok(statement
            .query_map([], read_rule)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Stores `rule` under `id` after the last rule.
    pub fn append_regex_rule(&self, id: Uuid, rule: &RegexRule) -> Result<()> {
        insert(&self.conn, id, None, rule)
    }

    /// Replaces every field of the rule `id`, keeping its place. Errors with
    /// [`DbError::RegexRuleNotFound`].
    pub fn update_regex_rule(&self, id: Uuid, rule: &RegexRule) -> Result<()> {
        let (scopes, targets) = encode_sets(id, rule)?;
        let changed = self
            .conn
            .execute(
                "UPDATE regex_rules SET name = ?1, pattern = ?2, replacement = ?3, scopes = ?4,
                     targets = ?5, enabled = ?6
                 WHERE id = ?7",
                params![
                    rule.name,
                    rule.pattern,
                    rule.replacement,
                    scopes,
                    targets,
                    rule.enabled,
                    id.to_string(),
                ],
            )
            .map_err(write_error(id, "update"))?;
        require_rule(changed, id)
    }

    /// Errors with [`DbError::RegexRuleNotFound`].
    pub fn set_regex_rule_enabled(&self, id: Uuid, enabled: bool) -> Result<()> {
        let changed = self
            .conn
            .execute(
                "UPDATE regex_rules SET enabled = ?1 WHERE id = ?2",
                params![enabled, id.to_string()],
            )
            .map_err(write_error(id, "toggle"))?;
        require_rule(changed, id)
    }

    /// Errors with [`DbError::RegexRuleNotFound`].
    pub fn delete_regex_rule(&self, id: Uuid) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM regex_rules WHERE id = ?1", [id.to_string()])
            .map_err(write_error(id, "delete"))?;
        require_rule(changed, id)
    }

    /// Stores a disabled copy of the rule `source` under `copy`, named its name followed by
    /// " (copy)", directly below it, in one transaction. Errors with [`DbError::RegexRuleNotFound`].
    pub fn duplicate_regex_rule(&mut self, source: Uuid, copy: Uuid) -> Result<()> {
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = ordered_ids(&transaction)?;
        let index = index_of(&ids, source)?;
        transaction
            .execute(
                "INSERT INTO regex_rules
                     (id, position, name, pattern, replacement, scopes, targets, enabled)
                 SELECT ?1, (SELECT MAX(position) + 1 FROM regex_rules), name || ' (copy)', pattern,
                        replacement, scopes, targets, 0
                 FROM regex_rules WHERE id = ?2",
                params![copy.to_string(), source.to_string()],
            )
            .map_err(write_error(source, "duplicate"))?;
        ids.insert(index + 1, copy);
        rewrite_positions(&transaction, &ids)?;
        transaction.commit()?;
        Ok(())
    }

    /// Moves the rule `id` to just before the first of `followers` that is stored, or last when
    /// none is, in one transaction. Errors with [`DbError::RegexRuleNotFound`] for `id` alone.
    pub fn move_regex_rule(&mut self, id: Uuid, followers: &[Uuid]) -> Result<()> {
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = ordered_ids(&transaction)?;
        ids.remove(index_of(&ids, id)?);
        let place = followers
            .iter()
            .find_map(|follower| ids.iter().position(|stored| stored == follower))
            .unwrap_or(ids.len());
        ids.insert(place, id);
        rewrite_positions(&transaction, &ids)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_core::regex_rules::{Scope, Target};

    use super::*;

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
        ["a", "b", "c"].map(|name| {
            let id = Uuid::new_v4();
            db.append_regex_rule(id, &rule(name)).unwrap();
            id
        })
    }

    #[test]
    fn an_update_replaces_the_fields_and_keeps_the_place() {
        let db = Database::in_memory();
        let [_, b, _] = store_three(&db);
        let edited = RegexRule {
            scopes: BTreeSet::from([Scope::Export]),
            targets: BTreeSet::new(),
            enabled: false,
            ..rule("edited")
        };

        db.update_regex_rule(b, &edited).unwrap();

        assert_eq!(
            db.list_regex_rules().unwrap()[1],
            StoredRegexRule {
                id: b,
                rule: edited
            }
        );
        assert_eq!(names(&db), ["a", "edited", "c"]);
    }

    #[test]
    fn moving_a_rule_puts_it_before_the_first_follower_still_stored() {
        let db = Database::in_memory();
        let [a, b, c] = store_three(&db);
        let mut db = db;

        db.move_regex_rule(c, &[a, b]).unwrap();
        assert_eq!(names(&db), ["c", "a", "b"]);
        db.move_regex_rule(c, &[]).unwrap();
        assert_eq!(names(&db), ["a", "b", "c"]);
        db.move_regex_rule(a, &[Uuid::new_v4(), c]).unwrap();
        assert_eq!(names(&db), ["b", "a", "c"]);
        db.move_regex_rule(a, &[c]).unwrap();
        assert_eq!(names(&db), ["b", "a", "c"]);
        db.move_regex_rule(b, &[Uuid::new_v4()]).unwrap();
        assert_eq!(names(&db), ["a", "c", "b"]);
    }

    #[test]
    fn a_toggle_sets_only_the_enabled_flag() {
        let db = Database::in_memory();
        let [_, b, _] = store_three(&db);

        db.set_regex_rule_enabled(b, false).unwrap();
        assert_eq!(
            db.list_regex_rules().unwrap()[1].rule,
            RegexRule {
                enabled: false,
                ..rule("b")
            }
        );
        db.set_regex_rule_enabled(b, true).unwrap();
        assert_eq!(db.list_regex_rules().unwrap()[1].rule, rule("b"));
    }

    #[test]
    fn a_deleted_rule_leaves_the_others_in_order_and_new_ones_go_last() {
        let db = Database::in_memory();
        let [_, b, _] = store_three(&db);

        db.delete_regex_rule(b).unwrap();
        db.append_regex_rule(Uuid::new_v4(), &rule("d")).unwrap();

        assert_eq!(names(&db), ["a", "c", "d"]);
    }

    #[test]
    fn every_operation_on_a_missing_rule_is_refused_as_not_found() {
        let mut db = Database::in_memory();
        store_three(&db);
        let missing = Uuid::new_v4();
        let not_found = |result: std::result::Result<(), DbError>| {
            assert!(
                matches!(result, Err(DbError::RegexRuleNotFound { id }) if id == missing),
                "{result:?}"
            );
        };

        not_found(db.update_regex_rule(missing, &rule("x")));
        not_found(db.set_regex_rule_enabled(missing, false));
        not_found(db.delete_regex_rule(missing));
        not_found(db.move_regex_rule(missing, &[]));
        not_found(db.duplicate_regex_rule(missing, Uuid::new_v4()));
        assert_eq!(names(&db), ["a", "b", "c"]);
    }
}
