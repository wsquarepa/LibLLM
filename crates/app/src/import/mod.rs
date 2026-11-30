//! The one import engine behind `admc import` and the app's Import view (ADR-0023).
//!
//! The engine owns detection order, forced kinds, size checks and per-item results. Each
//! importable kind is an adapter module declaring its extensions, signature, parser with size
//! cap, per-item preview line and storage operations. The engine never interprets storage keys:
//! a [`StoredItem`] carries one opaquely, so a kind's key scheme can change behind its adapter.

mod character_card;
mod persona;
mod system_prompt;
mod world_book;

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use adamantine_core::character::{CharacterCard, CharacterError, slugify};
use adamantine_core::persona::PersonaFile;
use adamantine_core::system_prompt::SystemPromptFile;
use adamantine_core::worldinfo::{ParseWorldBookError, WorldBook};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use serde_json::{Map, Value};

/// A kind of stored item an import can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    CharacterCard,
    WorldBook,
    Persona,
    SystemPrompt,
}

/// The kinds that detection tries, in the fixed order of ADR-0023: macro, each preset kind,
/// World book, theme set, then Character card. A new signature-keyed kind registers by taking
/// its place here. Persona and System prompt have no signature, so a file of theirs is never
/// detected and needs its kind chosen.
const DETECTION_ORDER: [ImportKind; 2] = [ImportKind::WorldBook, ImportKind::CharacterCard];

const ALL_KINDS: [ImportKind; 4] = [
    ImportKind::CharacterCard,
    ImportKind::WorldBook,
    ImportKind::Persona,
    ImportKind::SystemPrompt,
];

impl ImportKind {
    /// The lowercase file extensions, without the dot, that this kind's parser reads.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::CharacterCard => character_card::EXTENSIONS,
            Self::WorldBook => world_book::EXTENSIONS,
            Self::Persona => persona::EXTENSIONS,
            Self::SystemPrompt => system_prompt::EXTENSIONS,
        }
    }

    /// The largest file, in bytes, this kind's parser reads for the given lowercase extension.
    fn size_cap(self, extension: &str) -> u64 {
        match self {
            Self::CharacterCard => character_card::size_cap(extension),
            Self::WorldBook => world_book::SIZE_CAP,
            Self::Persona => persona::SIZE_CAP,
            Self::SystemPrompt => system_prompt::SIZE_CAP,
        }
    }

    fn accepts(self, extension: &str) -> bool {
        self.extensions().contains(&extension)
    }

    fn signature_matches(self, file: &FileContent<'_>) -> bool {
        match self {
            Self::CharacterCard => character_card::signature_matches(file),
            Self::WorldBook => world_book::signature_matches(file),
            Self::Persona | Self::SystemPrompt => false,
        }
    }

    fn parse(self, file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
        match self {
            Self::CharacterCard => character_card::parse(file).map(|card| vec![card]),
            Self::WorldBook => world_book::parse(file).map(|book| vec![book]),
            Self::Persona => persona::parse(file).map(|persona| vec![persona]),
            Self::SystemPrompt => system_prompt::parse(file).map(|prompt| vec![prompt]),
        }
    }
}

impl fmt::Display for ImportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CharacterCard => "Character card",
            Self::WorldBook => "World book",
            Self::Persona => "Persona",
            Self::SystemPrompt => "System prompt",
        })
    }
}

/// One item a file yields, ready to insert or to replace a stored item with.
#[derive(Debug)]
pub enum ImportItem {
    /// A card and, for a PNG card, the original file bytes kept as its picture (ADR-0014).
    CharacterCard {
        card: Box<CharacterCard>,
        picture: Option<Vec<u8>>,
    },
    WorldBook(WorldBook),
    Persona(PersonaFile),
    SystemPrompt(SystemPromptFile),
}

impl ImportItem {
    pub fn kind(&self) -> ImportKind {
        match self {
            Self::CharacterCard { .. } => ImportKind::CharacterCard,
            Self::WorldBook(_) => ImportKind::WorldBook,
            Self::Persona(_) => ImportKind::Persona,
            Self::SystemPrompt(_) => ImportKind::SystemPrompt,
        }
    }

    /// The name the item is stored and matched under.
    pub fn name(&self) -> &str {
        match self {
            Self::CharacterCard { card, .. } => &card.name,
            Self::WorldBook(book) => &book.name,
            Self::Persona(persona) => &persona.name,
            Self::SystemPrompt(prompt) => &prompt.name,
        }
    }

    /// One line describing the item's content, empty when there is nothing to show.
    pub fn preview(&self) -> String {
        match self {
            Self::CharacterCard { card, .. } => character_card::preview(card),
            Self::WorldBook(book) => world_book::preview(book),
            Self::Persona(persona) => first_line(&persona.persona),
            Self::SystemPrompt(prompt) => first_line(&prompt.content),
        }
    }
}

/// The first non-blank line of `text`, trimmed.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// A file read and parsed as one kind: one or more items.
#[derive(Debug)]
pub struct ParsedFile {
    kind: ImportKind,
    items: Vec<ImportItem>,
}

impl ParsedFile {
    /// The kind the file was detected as, or the kind it was forced to.
    pub fn kind(&self) -> ImportKind {
        self.kind
    }

    /// The file's items, at least one, in file order.
    pub fn items(&self) -> &[ImportItem] {
        &self.items
    }

    pub fn into_items(self) -> Vec<ImportItem> {
        self.items
    }
}

/// A file's bytes with what adapters need to recognize and parse them.
struct FileContent<'a> {
    path: &'a Path,
    extension: &'a str,
    bytes: &'a [u8],
    /// The top-level object of a `.json` file, which signatures are checked against.
    json_object: Option<Map<String, Value>>,
}

impl FileContent<'_> {
    fn text(&self) -> Result<&str, ImportError> {
        std::str::from_utf8(self.bytes).map_err(|source| ImportError::NotUtf8 {
            path: self.path.to_owned(),
            source,
        })
    }

    fn stem(&self) -> Result<&str, ImportError> {
        self.path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| ImportError::FileNameNotUtf8 {
                path: self.path.to_owned(),
            })
    }

    /// The file stem trimmed of surrounding whitespace, which names a Persona or System prompt.
    fn name_from_stem(&self) -> Result<String, ImportError> {
        Ok(self.stem()?.trim().to_owned())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{path}: file not found")]
    NotFound { path: PathBuf },

    #[error("{path}: not a regular file")]
    NotRegularFile { path: PathBuf },

    #[error("failed to read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{path}: unsupported file extension '.{extension}'; supported: {supported}")]
    UnsupportedExtension {
        path: PathBuf,
        extension: String,
        supported: String,
    },

    #[error("{path}: a {kind} cannot be read from a '.{extension}' file")]
    ExtensionNotAccepted {
        path: PathBuf,
        kind: ImportKind,
        extension: String,
    },

    #[error("{path}: file is too large to import ({bytes} bytes; limit is {limit} bytes)")]
    TooLarge {
        path: PathBuf,
        bytes: u64,
        limit: u64,
    },

    #[error("{path}: file is not valid UTF-8: {source}")]
    NotUtf8 {
        path: PathBuf,
        #[source]
        source: std::str::Utf8Error,
    },

    #[error("{path}: file name is not valid UTF-8")]
    FileNameNotUtf8 { path: PathBuf },

    #[error("{path}: file is not valid JSON: {source}")]
    InvalidJson {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// No signature matched, so the file's kind must be chosen. `candidates` lists the kinds
    /// that read its extension.
    #[error("{path}: the file's kind could not be detected; choose one of: {}", kind_list(.candidates))]
    KindNotDetected {
        path: PathBuf,
        candidates: Vec<ImportKind>,
    },

    #[error("{path}: {source}")]
    Card {
        path: PathBuf,
        #[source]
        source: CharacterError,
    },

    #[error("{path}: failed to decode the card's picture: {source}")]
    Picture {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("{path}: {source}")]
    WorldBook {
        path: PathBuf,
        #[source]
        source: ParseWorldBookError,
    },

    #[error("{path}: the {kind} name is empty")]
    EmptyName { path: PathBuf, kind: ImportKind },

    #[error("{path}: the {kind} name \"{name}\" has no letters or digits to key it by")]
    NameWithoutKey {
        path: PathBuf,
        kind: ImportKind,
        name: String,
    },

    #[error("a {kind} named \"{name}\" already exists")]
    NameTaken { kind: ImportKind, name: String },

    #[error("cannot replace a stored {stored} with a {item}")]
    KindMismatch {
        stored: ImportKind,
        item: ImportKind,
    },

    #[error("failed to store {kind} \"{name}\": {source}")]
    Storage {
        kind: ImportKind,
        name: String,
        #[source]
        source: DbError,
    },

    #[error("failed to look up stored {kind} items: {source}")]
    Lookup {
        kind: ImportKind,
        #[source]
        source: DbError,
    },
}

fn kind_list(kinds: &[ImportKind]) -> String {
    kinds
        .iter()
        .map(ImportKind::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Reads and parses one file, detecting its kind by signature unless `forced` names it.
///
/// Detection tries the kinds that read the file's extension in the fixed detection order and
/// takes the first whose signature matches. A forced kind skips the signature check, so the
/// parser's own reason is reported when the file is not of that kind. The size cap of every
/// candidate kind is checked against the file's length before it is read.
///
/// Errors when the file is missing or unreadable, its extension is unsupported or not read by
/// the forced kind, it exceeds the cap, no signature matches, it does not parse, or an item's
/// name is empty or has nothing to key it by.
pub fn read_file(path: &Path, forced: Option<ImportKind>) -> Result<ParsedFile, ImportError> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let candidates = candidate_kinds(path, &extension, forced)?;
    let not_detected = || ImportError::KindNotDetected {
        path: path.to_owned(),
        candidates: kinds_reading(&extension),
    };
    if candidates.is_empty() {
        return Err(not_detected());
    }
    let limit = candidates
        .iter()
        .map(|kind| kind.size_cap(&extension))
        .max()
        .unwrap_or_default();
    let bytes = read_capped(path, limit)?;
    let json_object = if extension == "json" {
        json_object(path, &bytes)?
    } else {
        None
    };
    let file = FileContent {
        path,
        extension: &extension,
        bytes: &bytes,
        json_object,
    };
    let kind = match forced {
        Some(kind) => kind,
        None => candidates
            .iter()
            .copied()
            .find(|kind| kind.signature_matches(&file))
            .ok_or_else(not_detected)?,
    };
    let items = kind.parse(&file)?;
    for item in &items {
        check_name(path, item)?;
    }
    Ok(ParsedFile { kind, items })
}

/// The kinds a file may be parsed as: the forced kind, or the detectable kinds that read its
/// extension. Errors when no kind reads the extension or the forced kind does not.
fn candidate_kinds(
    path: &Path,
    extension: &str,
    forced: Option<ImportKind>,
) -> Result<Vec<ImportKind>, ImportError> {
    if kinds_reading(extension).is_empty() {
        let mut supported: Vec<&str> = ALL_KINDS
            .iter()
            .flat_map(|kind| kind.extensions().iter().copied())
            .collect();
        supported.sort_unstable();
        supported.dedup();
        return Err(ImportError::UnsupportedExtension {
            path: path.to_owned(),
            extension: extension.to_owned(),
            supported: supported
                .iter()
                .map(|extension| format!(".{extension}"))
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    match forced {
        Some(kind) if kind.accepts(extension) => Ok(vec![kind]),
        Some(kind) => Err(ImportError::ExtensionNotAccepted {
            path: path.to_owned(),
            kind,
            extension: extension.to_owned(),
        }),
        None => Ok(DETECTION_ORDER
            .into_iter()
            .filter(|kind| kind.accepts(extension))
            .collect()),
    }
}

fn kinds_reading(extension: &str) -> Vec<ImportKind> {
    ALL_KINDS
        .into_iter()
        .filter(|kind| kind.accepts(extension))
        .collect()
}

/// Reads at most `limit` bytes of a regular file, failing before the read when its length
/// already exceeds the limit and after it when the file grew past the limit meanwhile.
fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, ImportError> {
    let read_error = |source: std::io::Error| match source.kind() {
        std::io::ErrorKind::NotFound => ImportError::NotFound {
            path: path.to_owned(),
        },
        _ => ImportError::Read {
            path: path.to_owned(),
            source,
        },
    };
    let file = std::fs::File::open(path).map_err(read_error)?;
    let metadata = file.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(ImportError::NotRegularFile {
            path: path.to_owned(),
        });
    }
    let too_large = |bytes: u64| ImportError::TooLarge {
        path: path.to_owned(),
        bytes,
        limit,
    };
    if metadata.len() > limit {
        return Err(too_large(metadata.len()));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    let read = bytes.len() as u64;
    if read > limit {
        return Err(too_large(read));
    }
    Ok(bytes)
}

/// The file's top-level JSON object, or `None` when its JSON value is not an object.
fn json_object(path: &Path, bytes: &[u8]) -> Result<Option<Map<String, Value>>, ImportError> {
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(object)) => Ok(Some(object)),
        Ok(_) => Ok(None),
        Err(source) => Err(ImportError::InvalidJson {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Rejects an item whose trimmed name is empty, or whose name produces an empty slug. Every
/// adapter is slug-keyed until its kind's UUID migration (ADR-0018); the slug check goes away
/// with the last of those migrations.
fn check_name(path: &Path, item: &ImportItem) -> Result<(), ImportError> {
    let name = item.name();
    if name.trim().is_empty() {
        return Err(ImportError::EmptyName {
            path: path.to_owned(),
            kind: item.kind(),
        });
    }
    if slugify(name).is_empty() {
        return Err(ImportError::NameWithoutKey {
            path: path.to_owned(),
            kind: item.kind(),
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// An item in storage, found by name or just inserted. Its key is opaque to the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredItem {
    kind: ImportKind,
    key: String,
    name: String,
}

impl StoredItem {
    pub fn kind(&self) -> ImportKind {
        self.kind
    }

    /// The stored item's name, which may differ in case from the name it was found by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The key sessions and `admc` options such as `--character` refer to the item by.
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Every stored item of `kind` as `(key, name)` pairs.
fn stored_items(db: &Database, kind: ImportKind) -> Result<Vec<(String, String)>, ImportError> {
    match kind {
        ImportKind::CharacterCard => character_card::stored(db),
        ImportKind::WorldBook => world_book::stored(db),
        ImportKind::Persona => persona::stored(db),
        ImportKind::SystemPrompt => system_prompt::stored(db),
    }
    .map_err(|source| ImportError::Lookup { kind, source })
}

/// The key an item of this name is stored under. Every kind is slug-keyed until its UUID
/// migration (ADR-0018) moves it to a name lookup.
fn key_for(name: &str) -> String {
    slugify(name)
}

/// Finds the stored item of `kind` whose name matches `name` case-insensitively.
///
/// While a kind is slug-keyed this is the slug lookup, which also matches names that differ
/// only in punctuation or spacing, since such names would share a key.
///
/// Errors when the stored items cannot be listed.
pub fn find_by_name(
    db: &Database,
    kind: ImportKind,
    name: &str,
) -> Result<Option<StoredItem>, ImportError> {
    let key = key_for(name);
    Ok(stored_items(db, kind)?
        .into_iter()
        .find(|(stored_key, _)| *stored_key == key)
        .map(|(key, name)| StoredItem { kind, key, name }))
}

/// The names of every stored item of `kind`, in the order storage lists them.
///
/// Errors when the stored items cannot be listed.
pub fn list_names(db: &Database, kind: ImportKind) -> Result<Vec<String>, ImportError> {
    Ok(stored_items(db, kind)?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

/// Stores `item` as a new item.
///
/// Errors when storage refuses it, including when an item with its name already exists.
pub fn insert(db: &Database, item: &ImportItem) -> Result<StoredItem, ImportError> {
    let key = key_for(item.name());
    match item {
        ImportItem::CharacterCard { card, picture } => {
            character_card::insert(db, &key, card, picture.as_deref())
        }
        ImportItem::WorldBook(book) => world_book::insert(db, &key, book),
        ImportItem::Persona(persona) => persona::insert(db, &key, persona),
        ImportItem::SystemPrompt(prompt) => system_prompt::insert(db, &key, prompt),
    }
    .map_err(|source| storage_error(item, source))?;
    Ok(StoredItem {
        kind: item.kind(),
        key,
        name: item.name().to_owned(),
    })
}

/// Overwrites every field of `stored` with `item`'s in one transaction, keeping the stored
/// item's identity so every session reference to it survives.
///
/// Errors when the kinds differ, the stored item is gone, or storage fails; nothing changes then.
pub fn replace(
    db: &mut Database,
    stored: &StoredItem,
    item: &ImportItem,
) -> Result<(), ImportError> {
    if stored.kind != item.kind() {
        return Err(ImportError::KindMismatch {
            stored: stored.kind,
            item: item.kind(),
        });
    }
    let key = stored.key.as_str();
    match item {
        ImportItem::CharacterCard { card, picture } => {
            character_card::replace(db, key, card, picture.as_deref())
        }
        ImportItem::WorldBook(book) => world_book::replace(db, key, book),
        ImportItem::Persona(persona) => persona::replace(db, key, persona),
        ImportItem::SystemPrompt(prompt) => system_prompt::replace(db, key, prompt),
    }
    .map_err(|source| storage_error(item, source))
}

fn storage_error(item: &ImportItem, source: DbError) -> ImportError {
    ImportError::Storage {
        kind: item.kind(),
        name: item.name().to_owned(),
        source,
    }
}

/// The outcome of importing one item of a file.
#[derive(Debug)]
pub struct ItemResult {
    pub kind: ImportKind,
    pub name: String,
    pub outcome: Result<StoredItem, ImportError>,
}

/// Imports every item of one file as `admc import` does: an item whose name is taken by a
/// stored item fails, and nothing is ever overwritten. Each item succeeds or fails on its own.
///
/// Errors, before any item is stored, when [`read_file`] does.
pub fn import_without_overwrite(
    db: &Database,
    path: &Path,
    forced: Option<ImportKind>,
) -> Result<Vec<ItemResult>, ImportError> {
    let path_field = path.display().to_string();
    let parsed = adamantine_core::timed_result!(
        tracing::Level::INFO,
        "import.file",
        path = path_field.as_str(),
        forced = forced.is_some()
        ; { read_file(path, forced) }
    )?;
    Ok(parsed
        .into_items()
        .into_iter()
        .map(|item| {
            let outcome = insert_new(db, &item);
            tracing::debug!(
                kind = %item.kind(),
                result = if outcome.is_ok() { "ok" } else { "error" },
                "import.item"
            );
            ItemResult {
                kind: item.kind(),
                name: item.name().to_owned(),
                outcome,
            }
        })
        .collect())
}

fn insert_new(db: &Database, item: &ImportItem) -> Result<StoredItem, ImportError> {
    if let Some(found) = find_by_name(db, item.kind(), item.name())? {
        return Err(ImportError::NameTaken {
            kind: found.kind,
            name: found.name,
        });
    }
    insert(db, item)
}
