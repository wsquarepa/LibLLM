//! The instruct, context and reasoning preset rows, whatever their kind.
//!
//! A name is stored trimmed and must not be empty. Names are unique within a kind regardless of
//! case: the folded name (ADR-0018) is stored beside the name under a unique index, so every
//! write that sets a name sets its folded form with it. Each kind's default can never be deleted,
//! and its locked preset (Raw, Off) can never be changed or deleted (ADR-0029).

use adamantine_core::preset::{NamedPreset, Stored};
use adamantine_core::text::folded_name;
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Row, TransactionBehavior, ffi, params_from_iter};
use uuid::Uuid;

use super::{Database, is_constraint, read_uuid};
use crate::error::{DbError, Result};

/// A preset kind as its table stores it.
pub trait PresetRow: NamedPreset {
    /// The table holding the kind's rows.
    const TABLE: &'static str;
    /// The columns after `id` and `name` that hold a preset's content, in the order
    /// [`PresetRow::read`] reads them and [`PresetRow::content`] gives their values.
    const CONTENT_COLUMNS: &'static [&'static str];

    /// The preset in `row`, whose column 1 is `name` and whose following columns are
    /// [`PresetRow::CONTENT_COLUMNS`].
    fn read(row: &Row<'_>) -> rusqlite::Result<Self>;

    /// The values of [`PresetRow::CONTENT_COLUMNS`] for the preset stored as `id`. Errors when
    /// one cannot be encoded.
    fn content(&self, id: Uuid) -> Result<Vec<Value>>;
}

fn select<T: PresetRow>() -> String {
    format!(
        "SELECT id, name, {} FROM {}",
        T::CONTENT_COLUMNS.join(", "),
        T::TABLE
    )
}

fn read_stored<T: PresetRow>(row: &Row<'_>) -> rusqlite::Result<Stored<T>> {
    Ok(Stored {
        id: read_uuid(row, 0)?,
        preset: T::read(row)?,
    })
}

/// The trimmed `name`. Errors with [`DbError::BlankPresetName`] when nothing is left.
fn stored_name<T: PresetRow>(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(DbError::BlankPresetName { kind: T::KIND });
    }
    Ok(trimmed)
}

fn named_write_error<T: PresetRow>(
    source: rusqlite::Error,
    id: Uuid,
    name: &str,
    operation: &str,
) -> DbError {
    if is_constraint(&source, ffi::SQLITE_CONSTRAINT_UNIQUE) {
        DbError::PresetNameInUse {
            kind: T::KIND,
            name: name.to_owned(),
        }
    } else {
        DbError::Query {
            context: format!(
                "failed to {operation} {} preset {id} named {name:?}",
                T::KIND
            ),
            source,
        }
    }
}

fn require_preset<T: PresetRow>(changed: usize, id: Uuid) -> Result<()> {
    if changed == 0 {
        return Err(DbError::PresetNotFound { kind: T::KIND, id });
    }
    Ok(())
}

/// Errors with [`DbError::LockedPreset`] when `id` is the kind's locked preset.
fn refuse_locked<T: PresetRow>(id: Uuid) -> Result<()> {
    if T::LOCKED_ID != Some(id) {
        return Ok(());
    }
    #[expect(
        clippy::expect_used,
        reason = "every kind's locked preset is one of its built-ins"
    )]
    let name = T::built_ins()
        .into_iter()
        .find(|row| row.id == id)
        .map(|row| row.preset.name().to_owned())
        .expect("a kind's locked preset is one of its built-ins");
    Err(DbError::LockedPreset {
        kind: T::KIND,
        name,
    })
}

impl Database {
    /// Runs `write` against this database in one transaction, kept only when `write` succeeds,
    /// so a run of preset writes either all land or none do. A statement `write` turns into an
    /// outcome instead of an error (a name in use it reports, say) does not undo the others. Errors with
    /// what `write` returns, or a [`DbError`] when the transaction cannot start or commit,
    /// which includes starting one inside another.
    pub fn in_transaction<R, E: From<DbError>>(
        &self,
        write: impl FnOnce(&Self) -> std::result::Result<R, E>,
    ) -> std::result::Result<R, E> {
        let transaction = self.conn.unchecked_transaction().map_err(DbError::from)?;
        let outcome = write(self)?;
        transaction.commit().map_err(DbError::from)?;
        Ok(outcome)
    }

    /// The presets of kind `T`, ordered by name as stored.
    pub fn list_presets<T: PresetRow>(&self) -> Result<Vec<Stored<T>>> {
        let mut statement = self
            .conn
            .prepare(&format!("{} ORDER BY name", select::<T>()))?;
        Ok(statement
            .query_map([], read_stored)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The preset `id` of kind `T`. Errors with [`DbError::PresetNotFound`] when there is none.
    pub fn get_preset<T: PresetRow>(&self, id: Uuid) -> Result<Stored<T>> {
        self.conn
            .query_row(
                &format!("{} WHERE id = ?1", select::<T>()),
                [id.to_string()],
                read_stored,
            )
            .optional()?
            .ok_or(DbError::PresetNotFound { kind: T::KIND, id })
    }

    /// Stores `preset` as `id`, its name trimmed. Errors with [`DbError::BlankPresetName`] or
    /// [`DbError::PresetNameInUse`] when another preset of the kind has the name in any case.
    pub fn insert_preset<T: PresetRow>(&self, id: Uuid, preset: &T) -> Result<()> {
        let name = stored_name::<T>(preset.name())?;
        let mut values = vec![
            Value::from(id.to_string()),
            Value::from(name.to_owned()),
            Value::from(folded_name(name)),
        ];
        values.extend(preset.content(id)?);
        let placeholders: Vec<String> = (1..=values.len()).map(|n| format!("?{n}")).collect();
        self.conn
            .execute(
                &format!(
                    "INSERT INTO {} (id, name, name_key, {}) VALUES ({})",
                    T::TABLE,
                    T::CONTENT_COLUMNS.join(", "),
                    placeholders.join(", ")
                ),
                params_from_iter(values),
            )
            .map_err(|source| named_write_error::<T>(source, id, name, "insert"))?;
        Ok(())
    }

    /// Replaces the name, trimmed, and the whole content of preset `id` in one statement. Errors
    /// with [`DbError::LockedPreset`], [`DbError::BlankPresetName`],
    /// [`DbError::PresetNameInUse`] or [`DbError::PresetNotFound`].
    pub fn save_preset<T: PresetRow>(&self, id: Uuid, preset: &T) -> Result<()> {
        refuse_locked::<T>(id)?;
        let name = stored_name::<T>(preset.name())?;
        let mut values = vec![Value::from(name.to_owned()), Value::from(folded_name(name))];
        values.extend(preset.content(id)?);
        let assignments: Vec<String> = T::CONTENT_COLUMNS
            .iter()
            .enumerate()
            .map(|(index, column)| format!("{column} = ?{}", index + 3))
            .collect();
        let id_parameter = values.len() + 1;
        values.push(Value::from(id.to_string()));
        let changed = self
            .conn
            .execute(
                &format!(
                    "UPDATE {} SET name = ?1, name_key = ?2, {} WHERE id = ?{id_parameter}",
                    T::TABLE,
                    assignments.join(", ")
                ),
                params_from_iter(values),
            )
            .map_err(|source| named_write_error::<T>(source, id, name, "save"))?;
        require_preset::<T>(changed, id)
    }

    /// Changes only the name of preset `id`, trimmed. Errors as [`Database::save_preset`] does.
    pub fn rename_preset<T: PresetRow>(&self, id: Uuid, name: &str) -> Result<()> {
        refuse_locked::<T>(id)?;
        let name = stored_name::<T>(name)?;
        let changed = self
            .conn
            .execute(
                &format!(
                    "UPDATE {} SET name = ?1, name_key = ?2 WHERE id = ?3",
                    T::TABLE
                ),
                rusqlite::params![name, folded_name(name), id.to_string()],
            )
            .map_err(|source| named_write_error::<T>(source, id, name, "rename"))?;
        require_preset::<T>(changed, id)
    }

    /// Deletes preset `id`, running `before_commit` once the row is gone and keeping the delete
    /// only if it succeeds, so a change outside the database that must go with it is made in
    /// the same operation. Errors with [`DbError::KeptPreset`] for the kind's default and its
    /// locked preset, [`DbError::PresetNotFound`], or what `before_commit` returns.
    pub fn delete_preset<T: PresetRow, E: From<DbError>>(
        &mut self,
        id: Uuid,
        before_commit: impl FnOnce() -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        if id == T::DEFAULT_ID || T::LOCKED_ID == Some(id) {
            let name = self.get_preset::<T>(id)?.preset.name().to_owned();
            return Err(DbError::KeptPreset {
                kind: T::KIND,
                name,
            }
            .into());
        }
        let transaction = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(DbError::from)?;
        let deleted = transaction
            .execute(
                &format!("DELETE FROM {} WHERE id = ?1", T::TABLE),
                [id.to_string()],
            )
            .map_err(DbError::from)?;
        require_preset::<T>(deleted, id)?;
        before_commit()?;
        transaction.commit().map_err(DbError::from)?;
        Ok(())
    }
}
