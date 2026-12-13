//! SQLite/SQLCipher database layer with CRUD operations for all persistent entities.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusqlite::{Connection, OpenFlags, Row, types::Type};
use uuid::Uuid;

use crate::error::{DbError, Result};
use adamantine_core::crypto::DerivedKey;
use adamantine_core::session::{SaveMode, Session};
use adamantine_core::text::error_chain;

mod characters;
mod context_presets;
mod dismissed_templates;
pub mod export;
pub mod file_summaries;
mod instruct_presets;
mod library;
mod macros;
pub mod migrations;
mod personas;
mod presets;
mod prompts;
mod reasoning_presets;
mod regex_rules;
mod sampling_presets;
mod session_usage;
mod sessions;
mod worldbooks;

pub use characters::ResolvedCharacter;
pub use file_summaries::{FileSummaryRow, FileSummaryStatus};
pub use library::LibraryEntry;
pub use migrations::{
    CONTENT_TABLES, CURRENT_VERSION, ContentTable, LegacyMacro, MACRO_IMPORT_VERSION,
    MigrationInputs, PRESET_IMPORT_VERSION, legacy_macros,
};
pub use presets::PresetRow;
pub use sessions::{CharacterBinding, LastMessage, SessionListEntry};
pub use worldbooks::{WorldBookCounts, WorldBookListing};

static CIPHER_LOG_SUPPRESSED: OnceLock<()> = OnceLock::new();

/// Silence SQLCipher's default stderr diagnostics for this process.
///
/// SQLCipher writes ERROR/WARN-level messages (e.g. `hmac check failed` on
/// wrong-passkey attempts) to `stderr` through its own log sink, independent
/// of SQLite's `sqlite3_log` callback. Suppressing them keeps CLI stderr under
/// application control.
/// The log target is a process-wide static, so a single `PRAGMA cipher_log`
/// on any connection silences every subsequent SQLCipher operation.
///
/// Idempotent; only the first call performs the PRAGMA.
pub fn suppress_sqlcipher_log() {
    CIPHER_LOG_SUPPRESSED.get_or_init(|| {
        let result = Connection::open_in_memory()
            .and_then(|conn| conn.execute_batch("PRAGMA cipher_log = off;"));
        if let Err(err) = result {
            tracing::warn!(
                phase = "suppress",
                status = "error",
                error = %error_chain(&err),
                "sqlcipher.log",
            );
        }
    });
}

/// The content key stored beside a picture, which changes whenever its bytes do.
fn picture_key(png: &[u8]) -> String {
    blake3::hash(png).to_hex().to_string()
}

/// Whether `source` is SQLite refusing a write with the constraint `extended_code`, such as
/// `SQLITE_CONSTRAINT_UNIQUE`.
fn is_constraint(source: &rusqlite::Error, extended_code: i32) -> bool {
    source
        .sqlite_error()
        .is_some_and(|error| error.extended_code == extended_code)
}

/// Reads the UUID stored as text in column `index` of `row`.
fn read_uuid(row: &Row<'_>, index: usize) -> rusqlite::Result<Uuid> {
    let id: String = row.get(index)?;
    Uuid::parse_str(&id).map_err(|source| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(source))
    })
}

/// Reads the UUID stored as text in column `index` of `row`, if the column is not null.
pub(crate) fn read_optional_uuid(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<Uuid>> {
    match row.get_ref(index)? {
        rusqlite::types::ValueRef::Null => Ok(None),
        _ => read_uuid(row, index).map(Some),
    }
}

fn apply_key(conn: &Connection, key: &DerivedKey) -> Result<()> {
    conn.execute_batch(&key.key_pragma())
        .map_err(|source| DbError::Query {
            context: "failed to set database encryption key".to_owned(),
            source,
        })
}

fn require_current_schema(found: i64, path: &Path) -> Result<()> {
    if found < CURRENT_VERSION {
        return Err(DbError::SchemaOutdated {
            path: path.to_path_buf(),
            found,
            current: CURRENT_VERSION,
        });
    }
    Ok(())
}

/// Opens the connection at `path` with the key, WAL journaling, owner-only file permissions and
/// foreign keys that every database handle uses. The schema is left as it is.
fn connect(path: &Path, key: Option<&DerivedKey>) -> Result<Connection> {
    let conn = Connection::open(path).map_err(|source| DbError::Query {
        context: format!("failed to open database: {}", path.display()),
        source,
    })?;

    adamantine_core::crypto::chmod_0600(path).map_err(|source| DbError::Io {
        context: format!("failed to restrict permissions: {}", path.display()),
        source,
    })?;

    if let Some(key) = key {
        apply_key(&conn, key)?;
    }

    conn.execute_batch("PRAGMA journal_mode = WAL;")
        .map_err(|source| DbError::Query {
            context: "failed to enable WAL mode".to_owned(),
            source,
        })?;

    let path_wal = {
        let mut s = path.as_os_str().to_owned();
        s.push("-wal");
        std::path::PathBuf::from(s)
    };
    let path_shm = {
        let mut s = path.as_os_str().to_owned();
        s.push("-shm");
        std::path::PathBuf::from(s)
    };
    if path_wal.exists() {
        adamantine_core::crypto::chmod_0600(&path_wal).map_err(|source| DbError::Io {
            context: format!("failed to restrict permissions: {}", path_wal.display()),
            source,
        })?;
    }
    if path_shm.exists() {
        adamantine_core::crypto::chmod_0600(&path_shm).map_err(|source| DbError::Io {
            context: format!("failed to restrict permissions: {}", path_shm.display()),
            source,
        })?;
    }

    enable_foreign_keys(&conn)?;

    Ok(conn)
}

fn enable_foreign_keys(conn: &Connection) -> Result<()> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|source| DbError::Query {
            context: "failed to enable foreign keys".to_owned(),
            source,
        })
}

/// Result set returned by `Database::execute_query`.
pub struct QueryRows {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<rusqlite::types::Value>>,
}

/// Handle to an open SQLite/SQLCipher database with methods for all persistent entity operations.
pub struct Database {
    conn: Connection,
    path: PathBuf,
}

impl Database {
    /// Opens the database at `path`, creating it when missing, and migrates its schema to
    /// [`CURRENT_VERSION`]. Only a writer, which holds the data directory's lock, may call this.
    /// A writer must open a data directory through `adamantine_app::data_dir::open_database`:
    /// this migrates with default [`MigrationInputs`], so a pending preset, regex rule or macro
    /// import would be skipped for good.
    pub fn open(path: &Path, key: Option<&DerivedKey>) -> Result<Self> {
        Self::open_with_inputs(path, key, &MigrationInputs::default())
    }

    /// Opens and migrates the main database as in [`Self::open`], giving the pending migrations
    /// `inputs`.
    pub fn open_with_inputs(
        path: &Path,
        key: Option<&DerivedKey>,
        inputs: &MigrationInputs,
    ) -> Result<Self> {
        suppress_sqlcipher_log();
        let encrypted = key.is_some();
        let path_str = path.display().to_string();
        adamantine_core::timed_result!(
            tracing::Level::INFO,
            "db.open",
            path = path_str.as_str(),
            encrypted = encrypted
            ; {
                let conn = connect(path, key)?;
                migrations::run_migrations_with_inputs(&conn, inputs)?;
                Ok(Self { conn, path: path.to_path_buf() })
            }
        )
    }

    /// Opens an existing database read-only and requires the current schema.
    /// Returns [`DbError::Missing`] for a missing file or [`DbError::SchemaOutdated`] for an
    /// older schema. Other errors include failed reads and incorrect keys.
    pub fn open_for_reading(path: &Path, key: Option<&DerivedKey>) -> Result<Self> {
        Self::open_read_only(path, key)
    }

    /// Opens a connection without running migrations. The caller must hold the writer lock
    /// to write through this handle. Returns [`DbError::SchemaOutdated`] if the main connection
    /// has yet to apply the latest migration, plus any errors opening the connection.
    pub fn open_current(path: &Path, key: Option<&DerivedKey>) -> Result<Self> {
        suppress_sqlcipher_log();
        let encrypted = key.is_some();
        let path_str = path.display().to_string();
        adamantine_core::timed_result!(
            tracing::Level::DEBUG,
            "db.open_current",
            path = path_str.as_str(),
            encrypted = encrypted
            ; {
                let conn = connect(path, key)?;
                require_current_schema(migrations::schema_version(&conn)?, path)?;
                Ok(Self { conn, path: path.to_path_buf() })
            }
        )
    }

    /// Opens an existing database through a read-only connection, for a process that holds no
    /// writer lock and must leave the directory as it found it: nothing is created or migrated and
    /// the database file is never written. SQLite may still create the WAL sidecar files. Returns
    /// the schema error of [`Self::open_for_reading`], plus the errors of reading the database,
    /// which include a key that does not open it.
    pub fn open_read_only(path: &Path, key: Option<&DerivedKey>) -> Result<Self> {
        let (database, version) = Self::open_read_only_at_any_version(path, key)?;
        require_current_schema(version, path)?;
        Ok(database)
    }

    /// [`Self::open_read_only`] without the demand for a current schema, returning the schema
    /// version found. The caller may only read what a database of that version holds.
    pub fn open_read_only_at_any_version(
        path: &Path,
        key: Option<&DerivedKey>,
    ) -> Result<(Self, i64)> {
        suppress_sqlcipher_log();
        let encrypted = key.is_some();
        let path_str = path.display().to_string();
        adamantine_core::timed_result!(
            tracing::Level::INFO,
            "db.open_read_only",
            path = path_str.as_str(),
            encrypted = encrypted
            ; {
                Self::require_existing(path)?;
                let conn = Connection::open_with_flags(
                    path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
                .map_err(|source| DbError::Query {
                    context: format!("failed to open database read-only: {}", path.display()),
                    source,
                })?;
                if let Some(key) = key {
                    apply_key(&conn, key)?;
                }
                enable_foreign_keys(&conn)?;
                let version = migrations::schema_version(&conn)?;
                Ok((Self { conn, path: path.to_path_buf() }, version))
            }
        )
    }

    /// Checks whether a database file exists before obtaining its key.
    /// Returns [`DbError::Missing`] when absent or [`DbError::Io`] when it cannot be inspected.
    pub fn require_existing(path: &Path) -> Result<()> {
        if !path.try_exists().map_err(|source| DbError::Io {
            context: format!("failed to inspect database: {}", path.display()),
            source,
        })? {
            return Err(DbError::Missing {
                path: path.to_path_buf(),
            });
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// A migrated database in memory, with foreign keys enforced, for tests that need no file.
    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        migrations::run_migrations(&conn).unwrap();
        Self::from_connection(conn)
    }

    /// Wraps `conn` as it is, for tests that built the schema themselves.
    #[cfg(test)]
    pub(crate) fn from_connection(conn: Connection) -> Self {
        Self {
            conn,
            path: PathBuf::new(),
        }
    }

    /// The file this database was opened from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Re-encrypts the database from `old_key`, which opened this connection, to `new_key` in one
    /// transaction, and confirms it by opening the database with `new_key`.
    ///
    /// SQLCipher reports success even when it could not write, for example while another
    /// connection holds the write lock. It then leaves this connection reading with the old key
    /// and writing with the new one, so that its next write would destroy the database. An
    /// unconfirmed rekey therefore reopens this connection with `old_key`.
    ///
    /// Errors with [`DbError::RekeyUnconfirmed`] when the database does not open with `new_key`,
    /// with the error of reopening when that fails too (this handle then reaches no database),
    /// and with [`DbError::Query`] when SQLCipher refuses the rekey outright.
    pub fn rekey(&mut self, old_key: &DerivedKey, new_key: &DerivedKey) -> Result<()> {
        adamantine_core::timed_result!(tracing::Level::INFO, "db.rekey", ; {
            self.conn
                .execute_batch(&new_key.rekey_pragma())
                .map_err(|source| DbError::Query {
                    context: "failed to rekey database".to_owned(),
                    source,
                })?;
            let Err(source) = Self::open_read_only_at_any_version(&self.path, Some(new_key)) else {
                return Ok(());
            };
            // The old connection is closed first, so that a failure to reopen cannot leave it
            // in use.
            self.conn = Connection::open_in_memory()?;
            self.conn = connect(&self.path, Some(old_key))?;
            Err(DbError::RekeyUnconfirmed {
                path: self.path.clone(),
                source: Box::new(source),
            })
        })
    }

    /// Execute a single SQL statement that returns rows.
    /// Errors propagate the underlying rusqlite error verbatim, including
    /// `attempt to write a readonly database` when called on a connection
    /// opened with `PRAGMA query_only = ON`.
    ///
    /// Statements without result columns (plain `INSERT`, `UPDATE`, ...) yield
    /// no headers; callers read [`Database::changes`] afterwards for the
    /// affected-row count. Routing every statement through here handles
    /// `INSERT ... RETURNING`, bare `VALUES`, and comment-leading SQL uniformly,
    /// so callers must not reintroduce a leading-keyword heuristic.
    pub fn execute_query(&self, sql: &str) -> Result<QueryRows> {
        let mut stmt = self.conn.prepare(sql).map_err(|source| DbError::Query {
            context: "failed to prepare query".to_owned(),
            source,
        })?;
        let headers: Vec<String> = stmt.column_names().into_iter().map(str::to_owned).collect();
        let column_count = headers.len();
        let mut rows = Vec::new();
        let mut cursor = stmt.query([]).map_err(|source| DbError::Query {
            context: "failed to execute query".to_owned(),
            source,
        })?;
        while let Some(row) = cursor.next().map_err(|source| DbError::Query {
            context: "failed to read row".to_owned(),
            source,
        })? {
            let mut values = Vec::with_capacity(column_count);
            for idx in 0..column_count {
                values.push(row.get::<_, rusqlite::types::Value>(idx)?);
            }
            rows.push(values);
        }
        Ok(QueryRows { headers, rows })
    }

    /// Execute a single SQL statement that does not return rows.
    /// Returns the number of affected rows.
    pub fn execute_statement(&self, sql: &str) -> Result<usize> {
        self.conn.execute(sql, []).map_err(|source| DbError::Query {
            context: "failed to execute statement".to_owned(),
            source,
        })
    }

    /// Number of rows affected by the most recent INSERT/UPDATE/DELETE
    /// on this connection. Returns 0 for statements that did not modify rows
    /// (including SELECT, PRAGMA, schema changes, or no statement at all).
    pub fn changes(&self) -> u64 {
        self.conn.changes()
    }

    /// Expose the raw connection for crate-internal modules that build
    /// dynamic SQL outside the typed Database methods (e.g., the search executor).
    pub(crate) fn with_connection<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&Connection) -> R,
    {
        f(&self.conn)
    }

    /// Run one or more SQL statements, discarding any returned rows.
    /// Use for pragma-like operations and SQLCipher control statements
    /// (ATTACH ... KEY, SELECT sqlcipher_export, DETACH) where the result
    /// set is unused but the side effect is needed.
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        self.conn
            .execute_batch(sql)
            .map_err(|source| DbError::Query {
                context: "failed to execute batch".to_owned(),
                source,
            })
    }

    fn purge_table_in_txn(&self, table_name: &'static str, sql: &'static str) -> Result<u64> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|source| DbError::Query {
                context: format!("{table_name}: begin txn"),
                source,
            })?;
        let affected = self.conn.execute(sql, []).map_err(|source| DbError::Query {
            context: format!("failed to purge {table_name}"),
            source,
        });
        match affected {
            Ok(n) => {
                if let Err(commit_err) = self.conn.execute_batch("COMMIT") {
                    if let Err(rollback_err) = self.conn.execute_batch("ROLLBACK") {
                        tracing::warn!(
                            result = "error",
                            table = table_name,
                            error = %error_chain(&rollback_err),
                            "db.purge.rollback_failed"
                        );
                    }
                    return Err(DbError::Query {
                        context: format!("{table_name}: commit txn"),
                        source: commit_err,
                    });
                }
                Ok(n as u64)
            }
            Err(err) => {
                if let Err(rollback_err) = self.conn.execute_batch("ROLLBACK") {
                    tracing::warn!(
                        result = "error",
                        table = table_name,
                        error = %error_chain(&rollback_err),
                        "db.purge.rollback_failed"
                    );
                }
                Err(err)
            }
        }
    }

    pub fn purge_sessions(&self) -> Result<u64> {
        self.purge_table_in_txn("sessions", "DELETE FROM sessions")
    }

    pub fn purge_personas(&self) -> Result<u64> {
        self.purge_table_in_txn("personas", "DELETE FROM personas")
    }

    pub fn purge_worldbooks(&self) -> Result<u64> {
        self.purge_table_in_txn("worldbooks", "DELETE FROM worldbooks")
    }
}

/// Persists `session` according to `mode`, writing to `db` only when the mode is
/// [`SaveMode::Database`]. Non-persisting modes succeed without touching storage.
pub fn save_session_for_mode(
    mode: &SaveMode,
    session: &Session,
    db: Option<&mut Database>,
) -> Result<()> {
    match mode {
        SaveMode::None | SaveMode::PendingPasskey { .. } => Ok(()),
        SaveMode::Database { id } => {
            let db = db.ok_or(DbError::DatabaseNotAvailable {
                operation: "saving a session",
            })?;
            db.save_session(id, session)
        }
    }
}

/// Characters and personas stored by name for tests whose sessions refer to them, which the
/// foreign keys on those references require.
#[cfg(test)]
pub(crate) mod test_rows {
    use adamantine_core::character::CharacterId;
    use adamantine_core::persona::PersonaId;
    use rusqlite::{Connection, params};
    use uuid::Uuid;

    /// The id [`store_characters`] gives the character named `name`.
    pub fn character(name: &str) -> CharacterId {
        CharacterId::from_uuid(Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("character:{name}").as_bytes(),
        ))
    }

    /// The id [`store_personas`] gives the persona named `name`.
    pub fn persona(name: &str) -> PersonaId {
        PersonaId::from_uuid(Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("persona:{name}").as_bytes(),
        ))
    }

    /// Stores an empty live character for each of `names`.
    pub fn store_characters(conn: &Connection, names: &[&str]) {
        for name in names {
            conn.execute(
                "INSERT INTO characters (id, name, name_key, description, personality, scenario,
                     first_mes, mes_example, system_prompt, post_history_instructions,
                     alternate_greetings, created_at, updated_at)
                 VALUES (?1, ?2, lower(?2), '', '', '', '', '', '', '', '[]', 'now', 'now')",
                params![character(name).to_string(), name],
            )
            .unwrap();
        }
    }

    /// Stores an empty persona for each of `names`.
    pub fn store_personas(conn: &Connection, names: &[&str]) {
        for name in names {
            conn.execute(
                "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at)
                 VALUES (?1, ?2, lower(?2), '', 'now', 'now')",
                params![persona(name).to_string(), name],
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::Database;
    use adamantine_core::crypto::{derive_key, load_or_create_salt};
    use adamantine_core::session::{Message, Node, NodeId, Role, Session};

    fn make_key(dir: &TempDir) -> adamantine_core::crypto::DerivedKey {
        let salt_path = dir.path().join(".salt");
        let salt = load_or_create_salt(&salt_path).unwrap();
        derive_key("test-passkey", &salt).unwrap()
    }

    struct BranchingIds {
        branch_parent: NodeId,
        branch_leaf: NodeId,
    }

    fn build_branching_session() -> (Session, BranchingIds) {
        let mut session = Session::default();
        let root = session
            .tree
            .push(None, Message::new(Role::User, "root".to_owned()));
        let intro = session.tree.push(
            Some(root),
            Message::new(Role::Assistant, "intro".to_owned()),
        );
        let branch_parent = session.tree.push(
            Some(intro),
            Message::new(Role::User, "branch here".to_owned()),
        );
        session.tree.push(
            Some(branch_parent),
            Message::new(Role::Assistant, "left branch".to_owned()),
        );
        session.tree.set_head(Some(branch_parent));

        let right_branch = session.tree.push(
            Some(branch_parent),
            Message::new(Role::Assistant, "right branch".to_owned()),
        );
        let right_user = session.tree.push(
            Some(right_branch),
            Message::new(Role::User, "right follow-up".to_owned()),
        );
        let branch_leaf = session.tree.push(
            Some(right_user),
            Message::new(Role::Assistant, "right leaf".to_owned()),
        );

        (
            session,
            BranchingIds {
                branch_parent,
                branch_leaf,
            },
        )
    }

    #[test]
    fn encrypted_db_load_rehydrates_preferred_branch_choices() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("encrypted.db");
        let key = make_key(&dir);

        let (session, ids) = build_branching_session();
        let mut db = Database::open(&db_path, Some(&key)).unwrap();
        db.insert_session("enc-branch-test", &session).unwrap();
        drop(db);

        let db = Database::open(&db_path, Some(&key)).unwrap();
        let mut loaded = db.load_session("enc-branch-test").unwrap();

        loaded.tree.switch_to(ids.branch_parent);
        assert_eq!(loaded.tree.head(), Some(ids.branch_leaf));
    }

    #[test]
    fn a_rekey_that_sqlcipher_skips_is_reported_and_the_old_key_keeps_working() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("data.db");
        let key = |passkey: &str| {
            adamantine_core::crypto::derive_key(passkey, &[7; adamantine_core::crypto::SALT_LEN])
                .unwrap()
        };
        let (old, new) = (key("old"), key("new"));
        let mut db = Database::open(&path, Some(&old)).unwrap();
        db.execute_batch("PRAGMA busy_timeout = 0").unwrap();
        let writer = Database::open_current(&path, Some(&old)).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();

        let error = db.rekey(&old, &new).unwrap_err();

        assert!(
            matches!(error, crate::DbError::RekeyUnconfirmed { .. }),
            "{error:?}"
        );
        drop(writer);
        db.execute_batch("CREATE TABLE written_after(x); INSERT INTO written_after VALUES (1)")
            .unwrap();
        drop(db);
        let reopened = Database::open_current(&path, Some(&old)).unwrap();
        let check = reopened.execute_query("PRAGMA integrity_check").unwrap();
        assert_eq!(
            check.rows,
            [[rusqlite::types::Value::Text("ok".to_owned())]]
        );
    }

    #[test]
    fn execute_query_returns_rows_and_headers() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("plain.db");
        let db = Database::open(&db_path, None).unwrap();

        db.execute_statement(
            "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at) \
             VALUES ('alice', 'Alice', 'alice', 'curious', '2026-04-17T00:00:00Z', '2026-04-17T00:00:00Z')",
        )
        .unwrap();

        let rows = db
            .execute_query("SELECT id, name FROM personas ORDER BY id")
            .unwrap();

        assert_eq!(rows.headers, vec!["id".to_owned(), "name".to_owned()]);
        assert_eq!(rows.rows.len(), 1);
        let first = &rows.rows[0];
        assert_eq!(first.len(), 2);
        match (&first[0], &first[1]) {
            (rusqlite::types::Value::Text(s), rusqlite::types::Value::Text(n)) => {
                assert_eq!(s, "alice");
                assert_eq!(n, "Alice");
            }
            other => panic!("unexpected row values: {other:?}"),
        }
    }

    #[test]
    fn execute_statement_returns_affected_row_count() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("plain.db");
        let db = Database::open(&db_path, None).unwrap();

        let inserted = db
            .execute_statement(
                "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at) \
                 VALUES ('bob', 'Bob', 'bob', 'wise', '2026-04-17T00:00:00Z', '2026-04-17T00:00:00Z')",
            )
            .unwrap();
        assert_eq!(inserted, 1);
    }

    #[test]
    fn open_creates_new_database() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("test.db");

        let db = Database::open(&db_path, None).unwrap();

        let version: i64 = db
            .conn()
            .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, super::migrations::CURRENT_VERSION);
    }

    #[test]
    fn open_encrypted_database() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("encrypted.db");
        let key = make_key(&dir);

        {
            let db = Database::open(&db_path, Some(&key)).unwrap();
            db.conn()
                .execute(
                    "INSERT INTO sessions (id, created_at, updated_at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        "test-session-id",
                        "2026-01-01T00:00:00Z",
                        "2026-01-01T00:00:00Z"
                    ],
                )
                .unwrap();
        }

        {
            let db = Database::open(&db_path, Some(&key)).unwrap();
            let id: String = db
                .conn()
                .query_row(
                    "SELECT id FROM sessions WHERE id = ?1",
                    rusqlite::params!["test-session-id"],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(id, "test-session-id");
        }

        {
            let result = Database::open(&db_path, None);
            assert!(
                result.is_err(),
                "opening encrypted database without key should fail"
            );
        }
    }

    #[test]
    fn open_unencrypted_database() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("plain.db");

        {
            let db = Database::open(&db_path, None).unwrap();
            db.conn()
                .execute(
                    "INSERT INTO sessions (id, created_at, updated_at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        "plain-session-id",
                        "2026-01-01T00:00:00Z",
                        "2026-01-01T00:00:00Z"
                    ],
                )
                .unwrap();
        }

        {
            let db = Database::open(&db_path, None).unwrap();
            let id: String = db
                .conn()
                .query_row(
                    "SELECT id FROM sessions WHERE id = ?1",
                    rusqlite::params!["plain-session-id"],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(id, "plain-session-id");
        }
    }

    #[cfg(unix)]
    #[test]
    fn open_restricts_database_file_to_0600() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("perms.db");

        let _db = Database::open(&db_path, None).unwrap();

        let mode = std::fs::metadata(&db_path).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "database file must be owner read/write only"
        );
    }

    #[test]
    fn purge_table_in_txn_rollback_on_commit_failure() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path, None).unwrap();

        // Add a deferred FK that makes COMMIT fail when personas rows are deleted
        // (FK is DEFERRABLE INITIALLY DEFERRED so it passes at DELETE time but
        // fires at COMMIT).
        db.conn()
            .execute_batch(
                "CREATE TABLE blocker (
                    id INTEGER PRIMARY KEY,
                    persona_id TEXT NOT NULL
                        REFERENCES personas(id)
                        DEFERRABLE INITIALLY DEFERRED
                );",
            )
            .unwrap();

        db.execute_statement(
            "INSERT INTO personas (id, name, name_key, persona, created_at, updated_at) \
             VALUES ('alice', 'Alice', 'alice', 'curious', 'now', 'now')",
        )
        .unwrap();
        db.conn()
            .execute_batch("INSERT INTO blocker (id, persona_id) VALUES (1, 'alice')")
            .unwrap();

        // purge_personas issues BEGIN IMMEDIATE + DELETE FROM personas + COMMIT.
        // The COMMIT will fail due to the deferred FK from blocker.
        let result = db.purge_personas();
        assert!(result.is_err(), "expected COMMIT failure to surface as Err");

        // The connection must be usable after the failed purge, with no open transaction.
        let count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM personas", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            count, 1,
            "personas row must still exist after rolled-back purge"
        );

        // A subsequent purge call must not fail with 'cannot start a transaction
        // within a transaction'.
        let result2 = db.purge_personas();
        let err_msg = result2.unwrap_err().to_string();
        assert!(
            !err_msg.contains("within a transaction"),
            "connection left in open transaction: {err_msg}"
        );
    }

    #[test]
    fn upsert_message_on_a_fresh_connection_waits_for_a_write_lock_held_elsewhere() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("plain.db");
        let mut setup = Database::open(&db_path, None).unwrap();
        setup.insert_session("sess", &Session::default()).unwrap();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let holder_path = db_path.clone();
        let holder = std::thread::spawn(move || {
            let other = Database::open(&holder_path, None).unwrap();
            other.execute_batch("BEGIN IMMEDIATE").unwrap();
            held_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            other.execute_batch("COMMIT").unwrap();
        });
        held_rx.recv().unwrap();
        let node = Node {
            id: 0,
            parent: None,
            children: Vec::new(),
            message: Message::new(Role::User, "hello".to_owned()),
        };

        let mut fresh = Database::open(&db_path, None).unwrap();
        fresh.upsert_message("sess", &node).unwrap();
        holder.join().unwrap();

        assert_eq!(setup.load_session("sess").unwrap().tree.node_count(), 1);
    }
}
