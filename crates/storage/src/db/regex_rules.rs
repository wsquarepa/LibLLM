//! Regex rule rows: one list, ordered by `position`.
//!
//! Positions are distinct but need not be contiguous: a delete leaves a gap, and every write that
//! places a rule among the others rewrites all positions from 0 in one transaction.

use adamantine_core::redact::JsonError;
use adamantine_core::regex_rules::{RegexRule, StoredRegexRule};
use rusqlite::{Connection, Row, TransactionBehavior, params, types::Type};
use uuid::Uuid;

use super::{Database, read_uuid};
use crate::error::{DbError, Result};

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

fn write_error(id: Uuid, operation: &str) -> impl FnOnce(rusqlite::Error) -> DbError {
    let context = format!("failed to {operation} regex rule {id}");
    move |source| DbError::Query { context, source }
}

fn require_rule(changed: usize, id: Uuid) -> Result<()> {
    if changed == 0 {
        return Err(DbError::RegexRuleNotFound { id });
    }
    Ok(())
}

pub(super) fn insert(conn: &Connection, id: Uuid, position: i64, rule: &RegexRule) -> Result<()> {
    let (scopes, targets) = encode_sets(id, rule)?;
    conn.execute(
        "INSERT INTO regex_rules
             (id, position, name, pattern, replacement, scopes, targets, enabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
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
    let failed = |source| DbError::Query {
        context: "failed to rewrite the regex rule positions".to_owned(),
        source,
    };
    conn.execute("UPDATE regex_rules SET position = -1 - position", [])
        .map_err(failed)?;
    for (position, id) in (0_i64..).zip(ids) {
        conn.execute(
            "UPDATE regex_rules SET position = ?1 WHERE id = ?2",
            params![position, id.to_string()],
        )
        .map_err(failed)?;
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
        let (scopes, targets) = encode_sets(id, rule)?;
        self.conn
            .execute(
                "INSERT INTO regex_rules
                     (id, position, name, pattern, replacement, scopes, targets, enabled)
                 VALUES (?1, (SELECT COALESCE(MAX(position) + 1, 0) FROM regex_rules),
                         ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id.to_string(),
                    rule.name,
                    rule.pattern,
                    rule.replacement,
                    scopes,
                    targets,
                    rule.enabled,
                ],
            )
            .map_err(write_error(id, "append"))?;
        Ok(())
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
    /// " copy", directly below it, in one transaction. Errors with [`DbError::RegexRuleNotFound`].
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
                 SELECT ?1, (SELECT MAX(position) + 1 FROM regex_rules), name || ' copy', pattern,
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

    /// Moves the rule `id` so it is at `index` of the list, counting from 0, in one transaction.
    /// Errors with [`DbError::RegexRuleNotFound`], or [`DbError::RegexRuleIndexOutOfRange`] for
    /// an index past the last rule.
    pub fn move_regex_rule(&mut self, id: Uuid, index: usize) -> Result<()> {
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = ordered_ids(&transaction)?;
        let from = index_of(&ids, id)?;
        if index >= ids.len() {
            return Err(DbError::RegexRuleIndexOutOfRange {
                index,
                len: ids.len(),
            });
        }
        ids.remove(from);
        ids.insert(index, id);
        rewrite_positions(&transaction, &ids)?;
        transaction.commit()?;
        Ok(())
    }
}
