//! Sampling preset rows and their session links.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams, SamplingPreset};
use adamantine_core::text::folded_name;
use rusqlite::types::{Type, Value};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, ffi, params};
use uuid::Uuid;

use super::named_rows::require_row;
use super::presets::{PresetRow, select};
use super::{Database, is_constraint, read_uuid};
use crate::error::{DbError, ObjectKind, Result, query_error};

impl PresetRow for SamplingPreset {
    const OBJECT: ObjectKind = ObjectKind::SamplingPreset;
    const TABLE: &'static str = "sampling_presets";
    const CONTENT_COLUMNS: &'static [&'static str] = &[
        "temperature",
        "top_k",
        "top_p",
        "min_p",
        "repeat_last_n",
        "repeat_penalty",
        "max_tokens",
    ];

    fn row_name(&self) -> &str {
        &self.name
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: read_uuid(row, 0)?,
            name: row.get(1)?,
            params: SamplingParams {
                temperature: row.get(2)?,
                top_k: row.get(3)?,
                top_p: row.get(4)?,
                min_p: row.get(5)?,
                repeat_last_n: row.get(6)?,
                repeat_penalty: row.get(7)?,
                max_tokens: row.get(8)?,
            },
        })
    }

    /// Errors with [`DbError::NonFiniteSamplingParameter`] for a parameter JSON cannot hold.
    fn content(&self, id: Uuid) -> Result<Vec<Value>> {
        let sampling = &self.params;
        for (field, value) in [
            ("temperature", sampling.temperature),
            ("top_p", sampling.top_p),
            ("min_p", sampling.min_p),
            ("repeat_penalty", sampling.repeat_penalty),
        ] {
            if !value.is_finite() {
                return Err(DbError::NonFiniteSamplingParameter { id, field, value });
            }
        }
        Ok(vec![
            Value::from(sampling.temperature),
            Value::from(sampling.top_k),
            Value::from(sampling.top_p),
            Value::from(sampling.min_p),
            Value::from(sampling.repeat_last_n),
            Value::from(sampling.repeat_penalty),
            Value::from(sampling.max_tokens),
        ])
    }
}

fn named(id: Uuid, name: &str, sampling: &SamplingParams) -> SamplingPreset {
    SamplingPreset {
        id,
        name: name.to_owned(),
        params: sampling.clone(),
    }
}

impl Database {
    /// Every sampling preset, ordered by name ignoring case, while the other preset kinds list by
    /// exact name.
    pub fn list_sampling_presets(&self) -> Result<Vec<SamplingPreset>> {
        let mut presets: Vec<SamplingPreset> = self
            .list_presets()?
            .into_iter()
            .map(|row| row.preset)
            .collect();
        presets.sort_by_cached_key(|preset| folded_name(&preset.name));
        Ok(presets)
    }

    /// The preset `id`. Errors with [`DbError::NotFound`] when there is none.
    pub fn get_sampling_preset(&self, id: Uuid) -> Result<SamplingPreset> {
        Ok(self.get_preset(id)?.preset)
    }

    /// Stores a preset as `id` as [`Database::insert_preset`] does. Errors with
    /// [`DbError::NonFiniteSamplingParameter`] too.
    pub fn insert_sampling_preset(
        &self,
        id: Uuid,
        name: &str,
        sampling: &SamplingParams,
    ) -> Result<()> {
        self.insert_preset(id, &named(id, name, sampling))
    }

    /// Replaces the name and every parameter as [`Database::save_preset`] does. Errors with
    /// [`DbError::NonFiniteSamplingParameter`] too.
    pub fn save_sampling_preset(
        &self,
        id: Uuid,
        name: &str,
        sampling: &SamplingParams,
    ) -> Result<()> {
        self.save_preset(id, &named(id, name, sampling))
    }

    /// How many sessions use the preset `id`, which deleting it moves to Default.
    pub fn count_sessions_using_sampling_preset(&self, id: Uuid) -> Result<usize> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE sampling_preset_id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )?;
        usize::try_from(count).map_err(|source| {
            query_error(format_args!(
                "sampling preset {id} has a session count of {count}"
            ))(rusqlite::Error::FromSqlConversionFailure(
                0,
                Type::Integer,
                Box::new(source),
            ))
        })
    }

    /// Moves every session using the preset `id` to Default and deletes the preset in one
    /// transaction, and returns how many sessions it moved. Errors with
    /// [`DbError::DeleteDefaultSamplingPreset`] for Default and with [`DbError::NotFound`] when
    /// there is no preset `id`; nothing changes then.
    pub fn delete_sampling_preset(&mut self, id: Uuid) -> Result<usize> {
        if id == DEFAULT_SAMPLING_PRESET_ID {
            return Err(DbError::DeleteDefaultSamplingPreset);
        }
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_text = id.to_string();
        let moved = transaction.execute(
            "UPDATE sessions SET sampling_preset_id = ?1 WHERE sampling_preset_id = ?2",
            params![DEFAULT_SAMPLING_PRESET_ID.to_string(), id_text],
        )?;
        let deleted =
            transaction.execute("DELETE FROM sampling_presets WHERE id = ?1", [id_text])?;
        require_row(deleted, SamplingPreset::OBJECT, id)?;
        transaction.commit()?;
        Ok(moved)
    }

    /// The preset the session `session_id` uses. Errors with [`DbError::SessionNotFound`] when
    /// there is no such session.
    pub fn session_sampling_preset(&self, session_id: &str) -> Result<SamplingPreset> {
        self.conn
            .query_row(
                &format!(
                    "{} WHERE id = (SELECT sampling_preset_id FROM sessions WHERE id = ?1)",
                    select::<SamplingPreset>()
                ),
                [session_id],
                SamplingPreset::read,
            )
            .optional()?
            .ok_or_else(|| DbError::SessionNotFound {
                id: session_id.to_owned(),
            })
    }

    /// Makes the session `session_id` use the preset `preset_id`. Errors with
    /// [`DbError::SessionNotFound`] or [`DbError::NotFound`] when either is missing.
    pub fn set_session_sampling_preset(&self, session_id: &str, preset_id: Uuid) -> Result<()> {
        link_session(&self.conn, session_id, preset_id)
    }
}

pub(super) fn link_session(conn: &Connection, session_id: &str, preset_id: Uuid) -> Result<()> {
    let changed = conn
        .execute(
            "UPDATE sessions SET sampling_preset_id = ?1 WHERE id = ?2",
            params![preset_id.to_string(), session_id],
        )
        .map_err(|source| {
            if is_constraint(&source, ffi::SQLITE_CONSTRAINT_FOREIGNKEY) {
                DbError::NotFound {
                    kind: SamplingPreset::OBJECT,
                    id: preset_id,
                }
            } else {
                query_error(format_args!(
                    "failed to link session {session_id} to sampling preset {preset_id}"
                ))(source)
            }
        })?;
    if changed == 0 {
        return Err(DbError::SessionNotFound {
            id: session_id.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::SamplingParams;
    use uuid::Uuid;

    use crate::db::Database;
    use crate::error::{DbError, ObjectKind};

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        (dir, db)
    }

    #[test]
    fn presets_are_listed_by_name_without_regard_to_case() {
        let (_dir, db) = database();
        for name in ["zeta", "Alpha", "beta"] {
            db.insert_sampling_preset(Uuid::new_v4(), name, &SamplingParams::default())
                .unwrap();
        }

        let names: Vec<_> = db
            .list_sampling_presets()
            .unwrap()
            .into_iter()
            .map(|preset| preset.name)
            .collect();

        assert_eq!(names, ["Alpha", "beta", "Default", "zeta"]);
    }

    #[test]
    fn saving_changes_the_name_and_parameters_together_or_not_at_all() {
        let (_dir, db) = database();
        let id = Uuid::new_v4();
        db.insert_sampling_preset(id, "Draft", &SamplingParams::default())
            .unwrap();
        let edited = SamplingParams {
            temperature: 1.4,
            ..SamplingParams::default()
        };

        let taken = db.save_sampling_preset(id, "Default", &edited);
        assert!(
            matches!(&taken, Err(DbError::NameInUse { kind: ObjectKind::SamplingPreset, name }) if name == "Default"),
            "{taken:?}"
        );
        let unchanged = db.get_sampling_preset(id).unwrap();
        assert_eq!(
            (unchanged.name.as_str(), &unchanged.params),
            ("Draft", &SamplingParams::default())
        );

        db.save_sampling_preset(id, "Final", &edited).unwrap();
        let saved = db.get_sampling_preset(id).unwrap();
        assert_eq!((saved.name.as_str(), &saved.params), ("Final", &edited));
        assert!(matches!(
            db.save_sampling_preset(Uuid::new_v4(), "Other", &edited),
            Err(DbError::NotFound {
                kind: ObjectKind::SamplingPreset,
                ..
            })
        ));
    }

    #[test]
    fn a_parameter_json_cannot_hold_is_refused_and_changes_nothing() {
        let (_dir, db) = database();
        let id = Uuid::new_v4();
        db.insert_sampling_preset(id, "Kept", &SamplingParams::default())
            .unwrap();
        let before = db.list_sampling_presets().unwrap();
        let infinite = SamplingParams {
            min_p: f64::INFINITY,
            ..SamplingParams::default()
        };

        for refused in [
            db.insert_sampling_preset(Uuid::new_v4(), "New", &infinite),
            db.save_sampling_preset(id, "Kept", &infinite),
        ] {
            assert!(
                matches!(
                    refused,
                    Err(DbError::NonFiniteSamplingParameter { field: "min_p", .. })
                ),
                "{refused:?}"
            );
        }
        assert_eq!(db.list_sampling_presets().unwrap(), before);
    }

    #[test]
    fn the_sessions_using_a_preset_are_counted() {
        let (_dir, mut db) = database();
        let id = Uuid::new_v4();
        db.insert_sampling_preset(id, "Used", &SamplingParams::default())
            .unwrap();
        for session in ["one", "two", "three"] {
            db.insert_session(session, &adamantine_core::session::Session::default(), None)
                .unwrap();
        }
        db.set_session_sampling_preset("one", id).unwrap();
        db.set_session_sampling_preset("two", id).unwrap();

        assert_eq!(db.count_sessions_using_sampling_preset(id).unwrap(), 2);
        assert_eq!(db.delete_sampling_preset(id).unwrap(), 2);
        assert_eq!(db.count_sessions_using_sampling_preset(id).unwrap(), 0);
    }
}
