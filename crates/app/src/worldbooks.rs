//! Operations on the World book library: listing with counts, renaming, duplicating, attaching a
//! book to every chat, and deleting a book from everywhere.
//!
//! A book is attached to every chat by its UUID in the `config.toml` `worldbooks` list
//! (ADR-0027). That list may still hold 3.x names until the config rewrite after the World book
//! migration succeeds, so an entry counts as naming a book by [`configured_worldbook_id`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use adamantine_config::ConfigError;
use adamantine_core::crypto::{CryptoError, write_atomic_shared};
use adamantine_core::text::{first_free_name, folded_name};
use adamantine_core::worldinfo::{WorldBook, configured_worldbook_id, serialize_worldbook_json};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;
use uuid::Uuid;

use crate::prompt::global_worldbook_ids;

/// A stored World book as the Library describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldBookSummary {
    pub id: Uuid,
    pub name: String,
    pub entries: usize,
    /// How many of the entries are enabled.
    pub enabled: usize,
    /// How many sessions attach the book themselves.
    pub chats: usize,
    /// Whether the configuration attaches the book to every chat.
    pub global: bool,
}

/// A World book as the Library writes it to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldBookExport {
    pub name: String,
    /// The file name the save dialog suggests: the name, made safe to use as one.
    pub file_name: String,
    /// The normalized JSON, as [`serialize_worldbook_json`] writes it.
    pub json: String,
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("the World book could not be written as JSON")]
    Serialize(#[from] serde_json::Error),
}

#[derive(Debug, Error)]
pub enum WorldBookError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error(transparent)]
    Config(#[from] ConfigError),
}

/// Why [`delete`] failed. With [`DeleteError::Config`] the book is already gone.
#[derive(Debug, Error)]
pub enum DeleteError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error(
        "the World book was deleted, but config.toml could not be checked or updated to stop \
         attaching it to every chat"
    )]
    Config(#[source] ConfigError),
}

/// Every stored World book in name order, each marked global when the config at `config_path`
/// attaches it to every chat. Errors when the books cannot be read or the config cannot be read
/// or parsed.
pub fn list(db: &Database, config_path: &Path) -> Result<Vec<WorldBookSummary>, WorldBookError> {
    let config = adamantine_config::load_at(config_path)?;
    let global = global_worldbook_ids(&config.worldbooks, db)?;
    Ok(db
        .list_worldbook_counts()?
        .into_iter()
        .map(|counts| WorldBookSummary {
            global: global.contains(&counts.id),
            id: counts.id,
            name: counts.name,
            entries: counts.entries,
            enabled: counts.enabled,
            chats: counts.sessions,
        })
        .collect())
}

/// A stored World book as the composer's chip offers it to one Session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionBook {
    pub id: Uuid,
    pub name: String,
    pub entries: usize,
    /// Whether the configuration attaches the book to every chat, which the Session cannot undo.
    pub global: bool,
    /// Whether the Session attaches the book itself. A global book can be attached this way too,
    /// and the link matters again if the book stops being global.
    pub attached: bool,
}

impl SessionBook {
    /// Whether the book applies to the Session's turns: whether `applying_ids` holds it.
    pub fn applies(&self) -> bool {
        self.global || self.attached
    }
}

/// The World books that apply to a Session's turns, in the order their entries are scanned: the
/// `global` ones, which the configuration attaches to every chat, then the Session's own
/// `attached` ones, each once. A book applies when either list holds it.
pub(crate) fn applying_ids(global: &[Uuid], attached: &[Uuid]) -> Vec<Uuid> {
    let mut applying: Vec<Uuid> = Vec::with_capacity(global.len() + attached.len());
    for &id in global.iter().chain(attached) {
        if !applying.contains(&id) {
            applying.push(id);
        }
    }
    applying
}

/// Every stored World book in name order, with whether it is global (from the config at
/// `config_path`) and whether the Session `session_id` attaches it. Errors with
/// [`DbError::SessionNotFound`] when there is no such Session, and when the books cannot be read
/// or the config cannot be read or parsed.
pub fn for_session(
    db: &Database,
    config_path: &Path,
    session_id: &str,
) -> Result<Vec<SessionBook>, WorldBookError> {
    let attached = db.session_worldbooks(session_id)?;
    Ok(list(db, config_path)?
        .into_iter()
        .map(|book| SessionBook {
            attached: attached.contains(&book.id),
            id: book.id,
            name: book.name,
            entries: book.entries,
            global: book.global,
        })
        .collect())
}

/// Attaches the World book `id` to the Session, or detaches it, from its next turn. A global
/// book stays global. Errors with [`DbError::SessionNotFound`] and [`DbError::WorldbookNotFound`].
pub fn set_attached(
    db: &Database,
    session_id: &str,
    id: Uuid,
    attached: bool,
) -> Result<(), DbError> {
    db.set_session_worldbook(session_id, id, attached)?;
    tracing::info!(session_id, %id, attached, "worldbook.set_attached");
    Ok(())
}

/// The World book `id` as [`list`] describes it. Errors with [`DbError::WorldbookNotFound`] when
/// there is none.
pub fn summary(
    db: &Database,
    config_path: &Path,
    id: Uuid,
) -> Result<WorldBookSummary, WorldBookError> {
    list(db, config_path)?
        .into_iter()
        .find(|summary| summary.id == id)
        .ok_or(WorldBookError::Database(DbError::WorldbookNotFound { id }))
}

/// Renames the World book `id`, keeping every attachment, which refers to its UUID. Errors with
/// [`DbError::WorldbookNameInUse`] when another book has the name in any capitalisation, and
/// with [`DbError::BlankWorldbookName`] for a blank name.
pub fn rename(db: &Database, id: Uuid, name: &str) -> Result<(), DbError> {
    db.rename_worldbook(id, name)
}

/// The stored World book `id`, for the editor. Errors with [`DbError::WorldbookNotFound`] when
/// there is none.
pub fn load(db: &Database, id: Uuid) -> Result<WorldBook, DbError> {
    db.get_worldbook(id)
}

/// Stores `book` as the World book `id`, keeping its UUID and every attachment, or as a new book
/// under a new UUID when `id` is `None`. Returns the book's UUID. Errors with
/// [`DbError::WorldbookNameInUse`] when another book has the name in any capitalisation, and
/// with [`DbError::BlankWorldbookName`] for a blank name; nothing is stored then.
pub fn save(db: &Database, id: Option<Uuid>, book: &WorldBook) -> Result<Uuid, DbError> {
    match id {
        Some(id) => db.save_worldbook(id, book).map(|()| id),
        None => db.insert_worldbook(book),
    }
}

/// Why [`write_export`] could not write the file.
#[derive(Debug, Error)]
#[error("could not write the file {}", path.display())]
pub struct ExportFileError {
    path: PathBuf,
    #[source]
    source: CryptoError,
}

/// Writes `json` to `path`, replacing any file there all at once, so a failed write leaves the
/// earlier file as it was. The replacement is a new file renamed over the path: a symbolic or
/// hard link there is replaced, not written through. On Unix the file gets mode 0666 narrowed
/// by the umask, as a file the user's own tools create, because an export is meant to be shared.
pub fn write_export(path: &Path, json: &str) -> Result<(), ExportFileError> {
    write_atomic_shared(path, json.as_bytes()).map_err(|source| ExportFileError {
        path: path.to_path_buf(),
        source,
    })
}

const EXPORT_EXTENSION: &str = ".json";
const FALLBACK_BOOK_EXPORT_STEM: &str = "world-book";

/// The device names Windows reserves in any capitalisation, with or without an extension.
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The file name for exporting an item named `name`: the name with every character that a major
/// file system refuses in a file name replaced by `_` (the path separators, the Windows reserved
/// characters and control characters), then `.json`. A name left blank or made of dots only
/// becomes `fallback_stem`, and a `_` follows a Windows reserved device name before its first
/// dot.
pub(crate) fn export_file_name(name: &str, fallback_stem: &str) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return format!("{fallback_stem}{EXPORT_EXTENSION}");
    }
    let (device, rest) = stem.split_at(stem.find('.').unwrap_or(stem.len()));
    let device = device.trim_end();
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| device.eq_ignore_ascii_case(reserved))
    {
        format!("{device}_{rest}{EXPORT_EXTENSION}")
    } else {
        format!("{stem}{EXPORT_EXTENSION}")
    }
}

/// The World book `id` as the file the Library exports: its normalized JSON and the file name to
/// suggest. Errors with [`DbError::WorldbookNotFound`] when there is none.
pub fn export(db: &Database, id: Uuid) -> Result<WorldBookExport, ExportError> {
    let book = db.get_worldbook(id)?;
    Ok(WorldBookExport {
        file_name: export_file_name(&book.name, FALLBACK_BOOK_EXPORT_STEM),
        json: serialize_worldbook_json(&book)?,
        name: book.name,
    })
}

/// The first of "`source` (copy)", "`source` (copy 2)", "`source` (copy 3)" and so on whose
/// folded name is not in `taken`.
fn copy_name(source: &str, taken: &HashSet<String>) -> String {
    first_free_name(
        format!("{source} (copy)"),
        |number| format!("{source} (copy {number})"),
        |name| taken.contains(&folded_name(name)),
    )
}

/// Stores a copy of the World book `id` under a new UUID, with its entries and the first copy
/// name no book has in any capitalisation, attached to nothing. Returns the copy's UUID.
pub fn duplicate(db: &Database, id: Uuid) -> Result<Uuid, DbError> {
    let source = db.get_worldbook(id)?;
    let taken: HashSet<String> = db
        .list_worldbooks()?
        .iter()
        .map(|listing| folded_name(&listing.name))
        .collect();
    db.insert_worldbook(&WorldBook {
        name: copy_name(&source.name, &taken),
        entries: source.entries,
    })
}

fn stored_ids(db: &Database) -> Result<HashSet<Uuid>, DbError> {
    Ok(db
        .list_worldbooks()?
        .into_iter()
        .map(|listing| listing.id)
        .collect())
}

/// `entries` with the World book `id` listed when `global` and not listed otherwise, or `None`
/// when that is already so. An entry lists it when it resolves to it among `stored`.
fn with_global(
    entries: &[String],
    stored: &HashSet<Uuid>,
    id: Uuid,
    global: bool,
) -> Option<Vec<String>> {
    let names_it = |entry: &String| configured_worldbook_id(entry, stored) == Some(id);
    match (entries.iter().any(names_it), global) {
        (false, true) => Some(entries.iter().cloned().chain([id.to_string()]).collect()),
        (true, false) => Some(
            entries
                .iter()
                .filter(|entry| !names_it(entry))
                .cloned()
                .collect(),
        ),
        _ => None,
    }
}

/// Lists the World book `id` in, or removes it from, the `worldbooks` of the config at
/// `config_path`, which is written atomically and only when it changes.
fn write_global(
    config_path: &Path,
    stored: &HashSet<Uuid>,
    id: Uuid,
    global: bool,
) -> Result<(), ConfigError> {
    let mut config = adamantine_config::load_at(config_path)?;
    let Some(worldbooks) = with_global(&config.worldbooks, stored, id, global) else {
        return Ok(());
    };
    config.worldbooks = worldbooks;
    adamantine_config::save_at(config_path, &config)
}

/// Attaches the World book `id` to every chat, or stops attaching it, through the config at
/// `config_path`. A session's own attachment to the book is left as it is. Errors when the books
/// cannot be listed, or the config cannot be read, parsed or written.
pub fn set_global(
    db: &Database,
    config_path: &Path,
    id: Uuid,
    global: bool,
) -> Result<(), WorldBookError> {
    let stored = stored_ids(db)?;
    write_global(config_path, &stored, id, global)?;
    tracing::info!(%id, global, "worldbook.set_global");
    Ok(())
}

/// Deletes the World book `id` everywhere: its row, the session attachments that cascade with
/// it, and its entry in the `worldbooks` of the config at `config_path`. Errors with
/// [`DeleteError::Config`] when the config cannot be read, parsed or written after the row is
/// gone; a turn then skips the entry with a warning.
pub fn delete(db: &Database, config_path: &Path, id: Uuid) -> Result<(), DeleteError> {
    let stored = stored_ids(db)?;
    db.delete_worldbook(id)?;
    write_global(config_path, &stored, id, false).map_err(DeleteError::Config)
}

#[cfg(test)]
mod tests {
    use adamantine_core::text::error_chain;
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn a_good_export_write_replaces_the_earlier_file_and_a_failed_one_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("a directory is made");
        let file = dir.path().join("atlas.json");
        std::fs::write(&file, "earlier").expect("the earlier file is written");

        write_export(&file, "later").expect("the file is replaced");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "later");

        let missing = dir.path().join("missing").join("atlas.json");
        let error = write_export(&missing, "x").expect_err("a missing directory fails the write");
        let reported = error_chain(&error);
        assert!(
            reported.starts_with(&format!("could not write the file {}: ", missing.display())),
            "{reported}"
        );
        assert!(!missing.exists());
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        assert!(write_export(&dir.path().join("taken"), "x").is_err());
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            2,
            "no temporary file stays behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_exported_file_gets_the_mode_the_umask_gives_a_new_file_on_unix() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("a directory is made");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let reference = dir.path().join("reference");
        std::fs::File::create(&reference).expect("the reference file is created");
        let file = dir.path().join("atlas.json");

        write_export(&file, "{}").expect("the file is written");

        assert_eq!(mode(&file), mode(&reference), "0666 narrowed by the umask");
    }

    #[test]
    fn an_export_file_name_is_the_book_name_made_safe_with_a_json_extension() {
        assert_eq!(
            export_file_name("Atlas", FALLBACK_BOOK_EXPORT_STEM),
            "Atlas.json"
        );
        assert_eq!(
            export_file_name("  My Lore  ", FALLBACK_BOOK_EXPORT_STEM),
            "My Lore.json"
        );
        assert_eq!(
            export_file_name("a/b\\c:d*e?f\"g<h>i|j", FALLBACK_BOOK_EXPORT_STEM),
            "a_b_c_d_e_f_g_h_i_j.json"
        );
        assert_eq!(
            export_file_name("Etc...", FALLBACK_BOOK_EXPORT_STEM),
            "Etc.json"
        );
        assert_eq!(
            export_file_name("..", FALLBACK_BOOK_EXPORT_STEM),
            "world-book.json"
        );
        assert_eq!(
            export_file_name("", FALLBACK_BOOK_EXPORT_STEM),
            "world-book.json"
        );
    }

    #[test]
    fn an_export_file_name_suffixes_a_windows_reserved_device_name() {
        assert_eq!(
            export_file_name("con", FALLBACK_BOOK_EXPORT_STEM),
            "con_.json"
        );
        assert_eq!(
            export_file_name("LPT1", FALLBACK_BOOK_EXPORT_STEM),
            "LPT1_.json"
        );
        assert_eq!(
            export_file_name("Nul.old", FALLBACK_BOOK_EXPORT_STEM),
            "Nul_.old.json"
        );
        assert_eq!(
            export_file_name("aux .", FALLBACK_BOOK_EXPORT_STEM),
            "aux_.json"
        );
        assert_eq!(
            export_file_name("Aux .notes", FALLBACK_BOOK_EXPORT_STEM),
            "Aux_.notes.json"
        );
        assert_eq!(
            export_file_name("console", FALLBACK_BOOK_EXPORT_STEM),
            "console.json"
        );
        assert_eq!(
            export_file_name("COM10", FALLBACK_BOOK_EXPORT_STEM),
            "COM10.json"
        );
    }

    #[test]
    fn an_export_carries_the_name_the_file_name_and_the_normalized_json() {
        let dir = tempfile::tempdir().expect("a directory is made");
        let db = Database::open(&dir.path().join("data.db"), None).expect("the database opens");
        let id = save(
            &db,
            None,
            &WorldBook {
                name: "A/B".to_owned(),
                entries: vec![adamantine_core::worldinfo::Entry::blank()],
            },
        )
        .expect("the book is stored");

        let exported = export(&db, id).expect("the book is exported");

        assert_eq!(exported.name, "A/B");
        assert_eq!(exported.file_name, "A_B.json");
        let parsed = adamantine_core::worldinfo::parse_worldbook_json(&exported.json, "x")
            .expect("the JSON parses");
        assert_eq!(parsed.entries.len(), 1);
        assert!(!exported.json.contains(&id.to_string()));
        assert!(matches!(
            export(&db, Uuid::new_v4()),
            Err(ExportError::Database(DbError::WorldbookNotFound { .. }))
        ));
    }

    #[test]
    fn saving_a_book_keeps_its_uuid_and_a_new_one_is_stored_only_when_saved() {
        let dir = tempfile::tempdir().expect("a directory is made");
        let db = Database::open(&dir.path().join("data.db"), None).expect("the database opens");
        let book = |name: &str| WorldBook {
            name: name.to_owned(),
            entries: Vec::new(),
        };
        let id = save(&db, None, &book("Lore")).expect("a new book is stored");

        assert_eq!(
            save(&db, Some(id), &book("Legends")).expect("it is saved"),
            id
        );
        assert_eq!(db.get_worldbook(id).expect("it is stored").name, "Legends");
        assert_eq!(db.list_worldbooks().expect("books are listed").len(), 1);
        let other = save(&db, None, &book("Other")).expect("a second book is stored");
        assert!(matches!(
            save(&db, Some(other), &book("LEGENDS")),
            Err(DbError::WorldbookNameInUse { .. })
        ));
        assert!(matches!(
            save(&db, None, &book("  ")),
            Err(DbError::BlankWorldbookName)
        ));
    }

    #[test]
    fn a_book_applies_when_it_is_global_or_attached_and_toggling_leaves_global_alone() {
        let dir = tempfile::tempdir().expect("a directory is made");
        let mut db = Database::open(&dir.path().join("data.db"), None).expect("the database opens");
        let config_path = dir.path().join("config.toml");
        let book = |name: &str| WorldBook {
            name: name.to_owned(),
            entries: Vec::new(),
        };
        let own = save(&db, None, &book("Own")).expect("a book is stored");
        let global = save(&db, None, &book("Global")).expect("a book is stored");
        let neither = save(&db, None, &book("Neither")).expect("a book is stored");
        set_global(&db, &config_path, global, true).expect("the book is made global");
        let session = adamantine_core::session::generate_session_id();
        db.insert_session(&session, &adamantine_core::session::Session::default())
            .expect("the session is stored");

        set_attached(&db, &session, own, true).expect("the book is attached");
        set_attached(&db, &session, global, true).expect("the book is attached");
        let books = for_session(&db, &config_path, &session).expect("the books are listed");

        let applying: Vec<_> = books
            .iter()
            .filter(|book| book.applies())
            .map(|b| b.id)
            .collect();
        assert_eq!(applying, [global, own]);
        assert_eq!(
            BTreeSet::from_iter(applying_ids(&[global], &[own, global])),
            BTreeSet::from_iter(applying.iter().copied()),
            "a turn applies the books the chip checks"
        );
        assert!(
            books
                .iter()
                .any(|book| book.id == neither && !book.applies())
        );
        set_attached(&db, &session, global, false).expect("the link is removed");
        let books = for_session(&db, &config_path, &session).expect("the books are listed");
        assert!(
            books
                .iter()
                .find(|book| book.id == global)
                .is_some_and(|book| book.global && !book.attached)
        );
        assert!(matches!(
            for_session(&db, &config_path, "gone"),
            Err(WorldBookError::Database(DbError::SessionNotFound { .. }))
        ));
    }

    #[test]
    fn a_copy_takes_the_first_copy_name_free_in_any_capitalisation() {
        let taken = |names: &[&str]| names.iter().map(|name| folded_name(name)).collect();

        assert_eq!(copy_name("Lore", &taken(&[])), "Lore (copy)");
        assert_eq!(
            copy_name("Lore", &taken(&["LORE (COPY)", "lore (copy 2)"])),
            "Lore (copy 3)"
        );
        assert_eq!(copy_name("Lore", &taken(&["Lore (copy 2)"])), "Lore (copy)");
    }

    #[test]
    fn global_books_apply_first_and_each_book_applies_once() {
        let [shared, own, global] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];

        assert_eq!(
            applying_ids(&[global, shared], &[own, shared]),
            [global, shared, own]
        );
        assert_eq!(applying_ids(&[], &[own, shared]), [own, shared]);
    }
}
