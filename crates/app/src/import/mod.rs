//! The one import engine behind `admc import` and the app's Import view (ADR-0023).
//!
//! The engine owns detection order, chosen kinds, size checks and per-item results. Each
//! importable kind is an adapter module declaring its extensions, signature, parser with size
//! cap and per-item preview line.
//!
//! Every kind but Theme is an [`ObjectKind`] of the database, whose objects [`crate::stored`]
//! lists and finds. A theme is a file of the themes folder (ADR-0025), which the batch's stored
//! names and commit reach through the theme store.

mod batch;
mod character_card;
mod commit;
mod context;
mod instruct;
mod macro_file;
mod persona;
mod preset;
mod preset_export;
mod reasoning;
mod sampling;
mod system_prompt;
mod theme;
mod world_book;

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use adamantine_core::character::{CharacterCard, CharacterError};
use adamantine_core::macros::{Macro, MacroError, MacroNameError};
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{ContextPreset, InstructPreset, PresetKind, ReasoningPreset};
use adamantine_core::system_prompt::SystemPromptFile;
use adamantine_core::text::{folded_name, format_size};
use adamantine_core::worldinfo::{ParseWorldBookError, ParsedWorldBook};
use adamantine_storage::db::Database;
use adamantine_storage::{DbError, ObjectKind};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::sampling_presets::{self, SamplingDocument};
use crate::stored::{self, StoredId, StoredObject};
use crate::theme_store::{ThemeStoreError, ThemeWriteError, theme_name_key};
use crate::{preset_store, system_prompts};

pub use self::batch::{Batch, BatchEntry, CollisionChoice, Resolution, StoredNames, Taken};
pub use self::commit::{CommitError, CommitRow, commit, replaced_object};

/// A kind of item an import can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    /// An object of the database.
    Object(ObjectKind),
    /// A theme of a toolkit theme set, which only the desktop app imports.
    Theme,
}

/// What a signature can say a file is: one kind of item, or a SillyTavern master export, which
/// holds items of several kinds and so is no kind of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Kind(ImportKind),
    MasterExport,
}

/// The formats that detection tries, in the fixed order of ADR-0023: macro, each preset format
/// (the master export, then instruct, context, reasoning and sampling), World book, theme set,
/// then Character card. A new signature-keyed kind registers by taking its place here. Persona
/// and System prompt have no signature, so a file of theirs is never detected and needs its kind
/// chosen.
const DETECTION_ORDER: [Format; 9] = [
    Format::Kind(ImportKind::Object(ObjectKind::Macro)),
    Format::MasterExport,
    Format::Kind(ImportKind::Object(ObjectKind::Preset(PresetKind::Instruct))),
    Format::Kind(ImportKind::Object(ObjectKind::Preset(PresetKind::Context))),
    Format::Kind(ImportKind::Object(ObjectKind::Preset(
        PresetKind::Reasoning,
    ))),
    Format::Kind(ImportKind::Object(ObjectKind::SamplingPreset)),
    Format::Kind(ImportKind::Object(ObjectKind::Worldbook)),
    Format::Kind(ImportKind::Theme),
    Format::Kind(ImportKind::Object(ObjectKind::Character)),
];

const ALL_KINDS: [ImportKind; 10] = [
    ImportKind::Object(ObjectKind::Character),
    ImportKind::Object(ObjectKind::Worldbook),
    ImportKind::Object(ObjectKind::Persona),
    ImportKind::Object(ObjectKind::SystemPrompt),
    ImportKind::Theme,
    ImportKind::Object(ObjectKind::Preset(PresetKind::Instruct)),
    ImportKind::Object(ObjectKind::Preset(PresetKind::Context)),
    ImportKind::Object(ObjectKind::Preset(PresetKind::Reasoning)),
    ImportKind::Object(ObjectKind::SamplingPreset),
    ImportKind::Object(ObjectKind::Macro),
];

/// Where an import runs, which decides the kinds it offers: those it lists, detects and names
/// as candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSurface {
    /// The Import view, which offers every kind.
    DesktopApp,
    /// `admc import`, which offers every kind but Theme, since themes have no `admc` surface.
    Admc,
}

impl ImportSurface {
    pub fn offers(self, kind: ImportKind) -> bool {
        match self {
            Self::DesktopApp => true,
            Self::Admc => kind != ImportKind::Theme,
        }
    }
}

/// What settles a file's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadAs {
    /// Its content.
    Detected,
    /// Its content, and for a file whose content no kind recognises this kind, if its parser may
    /// read the file all the same: that of the list the file was opened from.
    DetectedOr(ImportKind),
    /// This kind, whatever the content: the user chose it for the file.
    Chosen(ImportKind),
}

impl ImportKind {
    /// The lowercase file extensions, without the dot, that this kind's parser reads.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Object(ObjectKind::Character) => character_card::EXTENSIONS,
            Self::Object(ObjectKind::Worldbook) => world_book::EXTENSIONS,
            Self::Object(ObjectKind::Persona) => persona::EXTENSIONS,
            Self::Object(ObjectKind::SystemPrompt) => system_prompt::EXTENSIONS,
            Self::Theme => theme::EXTENSIONS,
            Self::Object(ObjectKind::Preset(_)) => preset::EXTENSIONS,
            Self::Object(ObjectKind::SamplingPreset) => sampling::EXTENSIONS,
            Self::Object(ObjectKind::Macro) => macro_file::EXTENSIONS,
        }
    }

    /// The largest file, in bytes, this kind's parser reads for the given lowercase extension.
    fn size_cap(self, extension: &str) -> u64 {
        match self {
            Self::Object(ObjectKind::Character) => character_card::size_cap(extension),
            Self::Object(ObjectKind::Worldbook) => world_book::SIZE_CAP,
            Self::Object(ObjectKind::Persona) => persona::SIZE_CAP,
            Self::Object(ObjectKind::SystemPrompt) => system_prompt::SIZE_CAP,
            Self::Theme => theme::SIZE_CAP,
            Self::Object(ObjectKind::Preset(_)) => preset::SIZE_CAP,
            Self::Object(ObjectKind::SamplingPreset) => sampling::SIZE_CAP,
            Self::Object(ObjectKind::Macro) => macro_file::SIZE_CAP,
        }
    }

    fn accepts(self, extension: &str) -> bool {
        self.extensions().contains(&extension)
    }

    fn signature_matches(self, file: &FileContent<'_>) -> bool {
        match self {
            Self::Object(ObjectKind::Character) => character_card::signature_matches(file),
            Self::Object(ObjectKind::Worldbook) => world_book::signature_matches(file),
            Self::Theme => theme::signature_matches(file),
            Self::Object(ObjectKind::Preset(PresetKind::Instruct)) => {
                instruct::signature_matches(file)
            }
            Self::Object(ObjectKind::Preset(PresetKind::Context)) => {
                context::signature_matches(file)
            }
            Self::Object(ObjectKind::Preset(PresetKind::Reasoning)) => {
                reasoning::signature_matches(file)
            }
            Self::Object(ObjectKind::SamplingPreset) => sampling::signature_matches(file),
            Self::Object(ObjectKind::Macro) => macro_file::signature_matches(file),
            Self::Object(ObjectKind::Persona | ObjectKind::SystemPrompt) => false,
        }
    }

    /// The key names of the kind are compared under: two names with one key collide.
    fn name_key(self, name: &str) -> String {
        match self {
            Self::Object(_) => folded_name(name),
            Self::Theme => theme_name_key(name),
        }
    }

    /// `name` made unique by `number`, as Rename numbers it: `name (2)`, except `name-2` for a
    /// Macro, whose name cannot hold whitespace.
    fn numbered_name(self, name: &str, number: u64) -> String {
        match self {
            Self::Object(ObjectKind::Macro) => macro_file::numbered_name(name, number),
            Self::Object(_) | Self::Theme => format!("{name} ({number})"),
        }
    }

    fn parse(self, file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
        let object = match self {
            Self::Theme => return theme::parse(file),
            Self::Object(ObjectKind::Character) => character_card::parse(file),
            Self::Object(ObjectKind::Worldbook) => world_book::parse(file),
            Self::Object(ObjectKind::Persona) => persona::parse(file),
            Self::Object(ObjectKind::SystemPrompt) => system_prompt::parse(file),
            Self::Object(ObjectKind::Preset(PresetKind::Instruct)) => instruct::parse(file),
            Self::Object(ObjectKind::Preset(PresetKind::Context)) => context::parse(file),
            Self::Object(ObjectKind::Preset(PresetKind::Reasoning)) => reasoning::parse(file),
            Self::Object(ObjectKind::SamplingPreset) => sampling::parse(file),
            Self::Object(ObjectKind::Macro) => macro_file::parse(file),
        };
        Ok(vec![ImportItem::Object(object?)])
    }
}

impl Format {
    fn accepts(self, extension: &str) -> bool {
        match self {
            Self::Kind(kind) => kind.accepts(extension),
            Self::MasterExport => preset_export::EXTENSIONS.contains(&extension),
        }
    }

    /// The master export is read wherever presets are: it has no kind `surface` could withhold.
    fn offered_by(self, surface: ImportSurface) -> bool {
        match self {
            Self::Kind(kind) => surface.offers(kind),
            Self::MasterExport => true,
        }
    }

    fn size_cap(self, extension: &str) -> u64 {
        match self {
            Self::Kind(kind) => kind.size_cap(extension),
            Self::MasterExport => preset_export::SIZE_CAP,
        }
    }

    fn signature_matches(self, file: &FileContent<'_>) -> bool {
        match self {
            Self::Kind(kind) => kind.signature_matches(file),
            Self::MasterExport => preset_export::signature_matches(file),
        }
    }

    fn parse(self, file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
        match self {
            Self::Kind(kind) => kind.parse(file),
            Self::MasterExport => {
                let objects = preset_export::parse(file)?;
                Ok(objects.into_iter().map(ImportItem::Object).collect())
            }
        }
    }
}

impl fmt::Display for ImportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Object(ObjectKind::Character) => "Character card",
            Self::Object(ObjectKind::Worldbook) => "World book",
            Self::Object(ObjectKind::Persona) => "Persona",
            Self::Object(ObjectKind::SystemPrompt) => "System prompt",
            Self::Theme => "Theme",
            Self::Object(ObjectKind::Preset(PresetKind::Instruct)) => "Instruct preset",
            Self::Object(ObjectKind::Preset(PresetKind::Context)) => "Context preset",
            Self::Object(ObjectKind::Preset(PresetKind::Reasoning)) => "Reasoning preset",
            Self::Object(ObjectKind::SamplingPreset) => "Sampling preset",
            Self::Object(ObjectKind::Macro) => "Macro",
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind(kind) => kind.fmt(f),
            Self::MasterExport => f.write_str("Master export"),
        }
    }
}

/// One item a file yields, ready to insert or to replace a stored item with.
#[derive(Clone, Debug)]
pub enum ImportItem {
    Object(ImportObject),
    /// An entry of a theme set's `themes` array as the set holds it: a theme object, or anything
    /// else, which the theme's own check refuses.
    Theme(Value),
}

/// The content of an item stored in the database.
#[derive(Clone, Debug)]
pub enum ImportObject {
    /// A card and, for a PNG card, the original file bytes kept as its picture (ADR-0014).
    CharacterCard {
        card: Box<CharacterCard>,
        picture: Option<Vec<u8>>,
        /// The recognised card fields the file held that the card does not keep.
        dropped: Vec<String>,
    },
    WorldBook(ParsedWorldBook),
    Persona(PersonaFile),
    SystemPrompt(SystemPromptFile),
    Instruct(Box<InstructPreset>),
    Context(ContextPreset),
    Reasoning(ReasoningPreset),
    Sampling(SamplingDocument),
    /// The `sysprompt` object of a master export. It is a System prompt in every way but its
    /// preview, which gives its size: nothing of it was a file's text to show a first line of.
    ExportedSystemPrompt(SystemPromptFile),
    Macro(Macro),
}

impl ImportItem {
    pub fn kind(&self) -> ImportKind {
        match self {
            Self::Object(object) => ImportKind::Object(object.kind()),
            Self::Theme(_) => ImportKind::Theme,
        }
    }

    /// The name the item is stored and matched under.
    pub fn name(&self) -> &str {
        match self {
            Self::Object(object) => object.name(),
            Self::Theme(theme) => theme::name(theme),
        }
    }

    /// Gives the item the name it is stored under instead of its own, as Rename does.
    pub fn set_name(&mut self, name: String) {
        match self {
            Self::Object(object) => object.set_name(name),
            Self::Theme(theme) => theme::set_name(theme, name),
        }
    }

    /// One line describing the item's content and what of it is left out, empty when there is
    /// nothing to show.
    pub fn preview(&self) -> String {
        match self {
            Self::Object(object) => object.preview(),
            Self::Theme(theme) => theme::preview(theme),
        }
    }
}

impl ImportObject {
    fn kind(&self) -> ObjectKind {
        match self {
            Self::CharacterCard { .. } => ObjectKind::Character,
            Self::WorldBook(_) => ObjectKind::Worldbook,
            Self::Persona(_) => ObjectKind::Persona,
            Self::SystemPrompt(_) | Self::ExportedSystemPrompt(_) => ObjectKind::SystemPrompt,
            Self::Instruct(_) => ObjectKind::Preset(PresetKind::Instruct),
            Self::Context(_) => ObjectKind::Preset(PresetKind::Context),
            Self::Reasoning(_) => ObjectKind::Preset(PresetKind::Reasoning),
            Self::Sampling(_) => ObjectKind::SamplingPreset,
            Self::Macro(_) => ObjectKind::Macro,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::CharacterCard { card, .. } => &card.name,
            Self::WorldBook(parsed) => &parsed.book.name,
            Self::Persona(persona) => &persona.name,
            Self::SystemPrompt(prompt) | Self::ExportedSystemPrompt(prompt) => &prompt.name,
            Self::Instruct(preset) => &preset.name,
            Self::Context(preset) => &preset.name,
            Self::Reasoning(preset) => &preset.name,
            Self::Sampling(preset) => &preset.name,
            Self::Macro(stored) => &stored.name,
        }
    }

    fn set_name(&mut self, name: String) {
        *match self {
            Self::CharacterCard { card, .. } => &mut card.name,
            Self::WorldBook(parsed) => &mut parsed.book.name,
            Self::Persona(persona) => &mut persona.name,
            Self::SystemPrompt(prompt) | Self::ExportedSystemPrompt(prompt) => &mut prompt.name,
            Self::Instruct(preset) => &mut preset.name,
            Self::Context(preset) => &mut preset.name,
            Self::Reasoning(preset) => &mut preset.name,
            Self::Sampling(preset) => &mut preset.name,
            Self::Macro(stored) => &mut stored.name,
        } = name;
    }

    /// What of the file's item is not stored, in plain words, or `None` when all of it is.
    fn left_out(&self) -> Option<String> {
        match self {
            Self::CharacterCard { dropped, .. } => {
                (!dropped.is_empty()).then(|| format!("{} left out", dropped.join(", ")))
            }
            Self::WorldBook(parsed) => world_book::left_out(parsed.left_out),
            _ => None,
        }
    }

    fn preview(&self) -> String {
        let content = match self {
            Self::CharacterCard { card, picture, .. } => {
                character_card::preview(card, picture.is_some())
            }
            Self::WorldBook(parsed) => world_book::preview(&parsed.book),
            Self::Persona(persona) => first_line(&persona.persona),
            Self::SystemPrompt(prompt) => first_line(&prompt.content),
            Self::Instruct(preset) => instruct::preview(preset),
            Self::Context(preset) => context::preview(preset),
            Self::Reasoning(preset) => reasoning::preview(preset),
            Self::Sampling(preset) => sampling::preview(preset),
            Self::ExportedSystemPrompt(prompt) => {
                counted(prompt.content.chars().count(), "character")
            }
            Self::Macro(stored) => first_line(&stored.template),
        };
        // What is lost comes first, where a line cut short still shows it.
        match self.left_out() {
            Some(left_out) => format!("{left_out}. {content}"),
            None => content,
        }
    }
}

/// `count` and `noun`, the noun in the plural unless the count is one.
fn counted(count: usize, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        count => format!("{count} {noun}s"),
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
    format: Format,
    items: Vec<ImportItem>,
}

impl ParsedFile {
    /// The kind the file was detected as, or the kind it was read as without. `None` for a master
    /// export, whose items each have a kind of their own.
    pub fn kind(&self) -> Option<ImportKind> {
        match self.format {
            Format::Kind(kind) => Some(kind),
            Format::MasterExport => None,
        }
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
    /// The top-level object of a `.json` file whose kind is to be detected, which signatures are
    /// checked against.
    json_object: Option<Map<String, Value>>,
}

impl FileContent<'_> {
    /// The format the file says it is, as Character cards and some lorebooks do.
    fn spec(&self) -> Option<&str> {
        self.json_object.as_ref()?.get("spec")?.as_str()
    }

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

    /// The file's top-level JSON object. Errors when the file is not UTF-8, not JSON, or JSON
    /// that is not an object.
    fn object(&self) -> Result<Map<String, Value>, ImportError> {
        match serde_json::from_str(self.text()?) {
            Ok(Value::Object(object)) => Ok(object),
            Ok(_) => Err(ImportError::NotJsonObject {
                path: self.path.to_owned(),
            }),
            Err(source) => Err(ImportError::InvalidJson {
                path: self.path.to_owned(),
                source: source.into(),
            }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{path}: file not found")]
    NotFound { path: PathBuf },

    #[error("{path}: not a regular file")]
    NotRegularFile { path: PathBuf },

    #[error("failed to read {path}")]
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

    #[error(
        "{path}: {} cannot be read from a '.{extension}' file; supported: {}",
        with_article(.kind), extension_list(.kind.extensions())
    )]
    ExtensionNotAccepted {
        path: PathBuf,
        kind: ImportKind,
        extension: String,
    },

    #[error("{path}: file is too large to import; the limit is {}", format_size(*.limit))]
    TooLarge {
        path: PathBuf,
        bytes: u64,
        limit: u64,
    },

    #[error("{path}: file is not valid UTF-8")]
    NotUtf8 {
        path: PathBuf,
        #[source]
        source: std::str::Utf8Error,
    },

    #[error("{path}: file name is not valid UTF-8")]
    FileNameNotUtf8 { path: PathBuf },

    #[error("{path}: file is not valid JSON")]
    InvalidJson {
        path: PathBuf,
        #[source]
        source: adamantine_core::redact::JsonError,
    },

    #[error("{path}: this file holds {}, not {}", with_article(.found), with_article(.wanted))]
    WrongKind {
        path: PathBuf,
        found: ImportKind,
        wanted: ImportKind,
    },

    /// No signature matched, so the file's kind must be chosen. `candidates` lists the kinds
    /// that read its extension.
    #[error("{path}: the file's kind could not be detected; choose one of: {}", kind_list(.candidates))]
    KindNotDetected {
        path: PathBuf,
        candidates: Vec<ImportKind>,
    },

    /// The file's `spec` names a format other than a Character card, and no signature matched.
    #[error("{path}: the file says it is a \"{spec}\", which no import reads")]
    UnknownSpec { path: PathBuf, spec: String },

    #[error("failed to read character card {path}")]
    Card {
        path: PathBuf,
        #[source]
        source: CharacterError,
    },

    #[error("{path}: failed to decode the card's picture")]
    Picture {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("failed to read World book {path}")]
    WorldBook {
        path: PathBuf,
        #[source]
        source: ParseWorldBookError,
    },

    #[error("{path}: the file's JSON is not an object")]
    NotJsonObject { path: PathBuf },

    #[error("{path}: not a valid {kind}")]
    InvalidPreset {
        path: PathBuf,
        kind: ImportKind,
        #[source]
        source: adamantine_core::redact::JsonError,
    },

    #[error("{path}: not a Macro file: {source}")]
    MacroFileShape {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("{path}: not a Macro file: its kind is \"{kind}\", not \"macro\"")]
    NotMacroFile { path: PathBuf, kind: String },

    #[error("{path}: the macro name \"{name}\" is not valid: {source}")]
    InvalidMacroName {
        path: PathBuf,
        name: String,
        #[source]
        source: MacroNameError,
    },

    #[error("{path}: the template of the macro \"{name}\" is not valid: {source}")]
    InvalidMacroTemplate {
        path: PathBuf,
        name: String,
        #[source]
        source: MacroError,
    },

    #[error("{path}: not a theme set: it has no `themes` list")]
    NotThemeSet { path: PathBuf },

    #[error("{path}: the theme set holds no themes")]
    EmptyThemeSet { path: PathBuf },

    #[error("{path}: the {kind} name is empty")]
    EmptyName { path: PathBuf, kind: ImportKind },

    #[error("{} named \"{name}\" already exists", with_article(.kind))]
    NameTaken { kind: ImportKind, name: String },

    #[error("the {kind} \"{name}\" to replace is no longer stored")]
    ReplacedItemGone { kind: ImportKind, name: String },

    #[error("cannot replace a stored {stored} with a {item}")]
    KindMismatch {
        stored: ImportKind,
        item: ImportKind,
    },

    #[error("failed to store {kind} \"{name}\"")]
    Storage {
        kind: ImportKind,
        name: String,
        #[source]
        source: Box<DbError>,
    },

    #[error("failed to look up stored {kind} items")]
    Lookup {
        kind: ImportKind,
        #[source]
        source: DbError,
    },

    /// `admc import` stores objects of the database only.
    #[error("a Theme is not stored in the database")]
    ThemeNotInDatabase,

    #[error("failed to read the names of the stored themes")]
    ThemeNames(#[source] ThemeStoreError),

    #[error("failed to store theme \"{name}\"")]
    ThemeStorage {
        name: String,
        #[source]
        source: Box<ThemeWriteError>,
    },
}

/// `kind` after "a" or "an".
fn with_article(kind: &ImportKind) -> String {
    match kind {
        ImportKind::Object(ObjectKind::Preset(PresetKind::Instruct)) => format!("an {kind}"),
        _ => format!("a {kind}"),
    }
}

fn extension_list(extensions: &[&str]) -> String {
    extensions
        .iter()
        .map(|extension| format!(".{extension}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn kind_list(kinds: &[ImportKind]) -> String {
    kinds
        .iter()
        .map(ImportKind::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Reads and parses one file as the kind `read_as` settles.
///
/// The file is opened first, so a missing file or a folder says so whatever its name.
/// Detection tries the kinds `surface` offers that read the file's extension in the fixed
/// detection order and takes the first whose signature matches, except that a file whose `spec`
/// says it is a Character card is one; a kind `read_as` names is read whether or not `surface`
/// offers it. A chosen kind skips the signature check and the engine's
/// own reading of JSON, so the parser's reason is reported when the file is not of that kind.
/// The file's length is checked before it is read against the largest cap among the kinds it may
/// be, and once its kind is known, against that kind's cap. The file's length and kind are
/// recorded in the `bytes` and `kind` fields of the caller's tracing span, where it declares them.
///
/// Errors when the file is missing or unreadable, its extension is unsupported or not read by
/// the chosen kind, it exceeds the cap, its kind is not settled, its `spec` names a format no
/// import reads, it does not parse, or an item's name is empty or not one its adapter can store.
pub fn read_file(
    path: &Path,
    read_as: ReadAs,
    surface: ImportSurface,
) -> Result<ParsedFile, ImportError> {
    let span = tracing::Span::current();
    if let ReadAs::Chosen(kind) = read_as {
        span.record("kind", tracing::field::display(kind));
    }
    let opened = open_regular_file(path)?;
    span.record("bytes", opened.length);
    let extension = lowercase_extension(path);
    let (detectable, otherwise) = candidates(path, &extension, read_as, surface)?;
    let not_detected = || ImportError::KindNotDetected {
        path: path.to_owned(),
        candidates: kinds_reading(&extension, surface),
    };
    let limit = detectable
        .iter()
        .chain(&otherwise)
        .map(|format| format.size_cap(&extension))
        .max()
        .ok_or_else(not_detected)?;
    let bytes = read_capped(path, opened, limit)?;
    let json_object = if !detectable.is_empty() && extension == "json" {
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
    let recognised = match file.spec() {
        Some(spec) if character_card::is_card_spec(spec) => {
            Some(Format::Kind(ImportKind::Object(ObjectKind::Character)))
        }
        _ => detectable
            .into_iter()
            .find(|format| format.signature_matches(&file)),
    };
    let format = match (recognised, file.spec()) {
        (Some(format), _) => format,
        (None, Some(spec)) => {
            return Err(ImportError::UnknownSpec {
                path: path.to_owned(),
                spec: spec.to_owned(),
            });
        }
        (None, None) => otherwise.ok_or_else(not_detected)?,
    };
    span.record("kind", tracing::field::display(format));
    let cap = format.size_cap(&extension);
    let length = bytes.len() as u64;
    if length > cap {
        return Err(ImportError::TooLarge {
            path: path.to_owned(),
            bytes: length,
            limit: cap,
        });
    }
    let items = format.parse(&file)?;
    for item in &items {
        check_name(path, item)?;
    }
    Ok(ParsedFile { format, items })
}

/// The formats a file's content is checked against, in detection order, and what it is read as
/// when it matches none of them.
///
/// Errors when the chosen kind does not read `extension`, or no kind `surface` offers does.
fn candidates(
    path: &Path,
    extension: &str,
    read_as: ReadAs,
    surface: ImportSurface,
) -> Result<(Vec<Format>, Option<Format>), ImportError> {
    let otherwise = match read_as {
        ReadAs::Chosen(kind) if kind.accepts(extension) => {
            return Ok((Vec::new(), Some(Format::Kind(kind))));
        }
        ReadAs::Chosen(kind) => {
            return Err(ImportError::ExtensionNotAccepted {
                path: path.to_owned(),
                kind,
                extension: extension.to_owned(),
            });
        }
        // A World book's signature is the field its parser cannot do without, so a file that
        // detection finds no book in is none.
        ReadAs::DetectedOr(ImportKind::Object(ObjectKind::Worldbook)) => None,
        ReadAs::DetectedOr(kind) if kind.accepts(extension) => Some(Format::Kind(kind)),
        ReadAs::DetectedOr(_) | ReadAs::Detected => None,
    };
    if kinds_reading(extension, surface).is_empty() {
        let mut supported: Vec<&str> = ALL_KINDS
            .iter()
            .filter(|kind| surface.offers(**kind))
            .flat_map(|kind| kind.extensions().iter().copied())
            .collect();
        supported.sort_unstable();
        supported.dedup();
        return Err(ImportError::UnsupportedExtension {
            path: path.to_owned(),
            extension: extension.to_owned(),
            supported: extension_list(&supported),
        });
    }
    let detectable = DETECTION_ORDER
        .into_iter()
        .filter(|format| format.offered_by(surface) && format.accepts(extension))
        .collect();
    Ok((detectable, otherwise))
}

/// The kinds `surface` offers whose parser reads `path`'s extension, in a fixed order: Character
/// card, World book, Persona, System prompt, Theme, Instruct, Context, Reasoning, Sampling,
/// Macro. Empty when no such kind reads it. A master export is not among them: it is only
/// detected.
pub fn kinds_reading_file(path: &Path, surface: ImportSurface) -> Vec<ImportKind> {
    kinds_reading(&lowercase_extension(path), surface)
}

fn lowercase_extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

fn kinds_reading(extension: &str, surface: ImportSurface) -> Vec<ImportKind> {
    ALL_KINDS
        .into_iter()
        .filter(|kind| surface.offers(*kind) && kind.accepts(extension))
        .collect()
}

/// A regular file opened for reading, with its length when it was opened.
struct OpenedFile {
    file: std::fs::File,
    length: u64,
}

fn read_error(path: &Path, source: std::io::Error) -> ImportError {
    match source.kind() {
        std::io::ErrorKind::NotFound => ImportError::NotFound {
            path: path.to_owned(),
        },
        _ => ImportError::Read {
            path: path.to_owned(),
            source,
        },
    }
}

/// Opens `path`, erroring with [`ImportError::NotFound`] when it is missing and
/// [`ImportError::NotRegularFile`] when it is a folder or another non-file.
fn open_regular_file(path: &Path) -> Result<OpenedFile, ImportError> {
    let file = std::fs::File::open(path).map_err(|source| read_error(path, source))?;
    let metadata = file.metadata().map_err(|source| read_error(path, source))?;
    if !metadata.is_file() {
        return Err(ImportError::NotRegularFile {
            path: path.to_owned(),
        });
    }
    Ok(OpenedFile {
        file,
        length: metadata.len(),
    })
}

/// Reads at most `limit` bytes of `opened`, failing before the read when its length already
/// exceeds the limit and after it when the file grew past the limit meanwhile.
fn read_capped(path: &Path, opened: OpenedFile, limit: u64) -> Result<Vec<u8>, ImportError> {
    let too_large = |bytes: u64| ImportError::TooLarge {
        path: path.to_owned(),
        bytes,
        limit,
    };
    if opened.length > limit {
        return Err(too_large(opened.length));
    }
    let mut bytes = Vec::new();
    opened
        .file
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| read_error(path, source))?;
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
            source: source.into(),
        }),
    }
}

/// Rejects an item whose trimmed name is empty, and a Macro whose name breaks the rest of the Macro
/// name rule.
///
/// A theme is exempt: its name is checked with the rest of the theme on its own row
/// ([`crate::theme_store::check_import`]), so a theme whose name is missing, empty or not a
/// string is refused alone, naming the key and value, and never stops the other themes of its
/// set.
fn check_name(path: &Path, item: &ImportItem) -> Result<(), ImportError> {
    let ImportItem::Object(object) = item else {
        return Ok(());
    };
    let name = object.name();
    if name.trim().is_empty() {
        return Err(ImportError::EmptyName {
            path: path.to_owned(),
            kind: item.kind(),
        });
    }
    match object {
        ImportObject::Macro(_) => macro_file::check_name(path, name),
        _ => Ok(()),
    }
}

/// [`stored::find`], with a failure that names the kind as an import does.
fn find(db: &Database, kind: ObjectKind, name: &str) -> Result<Option<StoredObject>, ImportError> {
    stored::find(db, kind, name).map_err(lookup_error(kind))
}

fn lookup_error(kind: ObjectKind) -> impl Fn(DbError) -> ImportError {
    move |source| ImportError::Lookup {
        kind: ImportKind::Object(kind),
        source,
    }
}

/// Stores `object` as a new one and returns its id.
///
/// Errors when storage refuses it, including when an object with its name already exists.
pub fn insert(db: &Database, object: &ImportObject) -> Result<StoredId, ImportError> {
    match object {
        ImportObject::CharacterCard { card, picture, .. } => db
            .insert_character_with_picture(card, picture.as_deref())
            .map(StoredId::Character),
        ImportObject::WorldBook(parsed) => {
            db.insert_worldbook(&parsed.book).map(StoredId::Worldbook)
        }
        ImportObject::Persona(persona) => db.insert_persona(persona).map(StoredId::Persona),
        ImportObject::SystemPrompt(prompt) | ImportObject::ExportedSystemPrompt(prompt) => {
            system_prompts::create(db, &prompt.name, &prompt.content).map(StoredId::SystemPrompt)
        }
        ImportObject::Instruct(preset) => preset_store::create(db, preset.as_ref())
            .map(|id| StoredId::Preset(PresetKind::Instruct, id)),
        ImportObject::Context(preset) => {
            preset_store::create(db, preset).map(|id| StoredId::Preset(PresetKind::Context, id))
        }
        ImportObject::Reasoning(preset) => {
            preset_store::create(db, preset).map(|id| StoredId::Preset(PresetKind::Reasoning, id))
        }
        ImportObject::Sampling(preset) => {
            sampling_presets::create(db, &preset.name, &preset.params).map(StoredId::SamplingPreset)
        }
        ImportObject::Macro(stored) => db
            .insert_macro(stored)
            .map(|()| StoredId::Macro(stored.name.clone())),
    }
    .map_err(|source| storage_error(object, source))
}

/// Overwrites every field of the stored object `id` with `object`'s in one transaction, keeping
/// its UUID so every session reference to it survives. A card or persona that brings no picture
/// clears the stored one, and a built-in system prompt keeps its name.
///
/// Errors when the kinds differ, the stored object is gone, or storage fails; nothing changes
/// then.
pub fn replace(db: &mut Database, id: &StoredId, object: &ImportObject) -> Result<(), ImportError> {
    match (id, object) {
        (StoredId::Character(id), ImportObject::CharacterCard { card, picture, .. }) => {
            db.replace_character(id, card, picture.as_deref())
        }
        (StoredId::Worldbook(id), ImportObject::WorldBook(parsed)) => {
            db.save_worldbook(*id, &parsed.book)
        }
        (StoredId::Persona(id), ImportObject::Persona(persona)) => db.replace_persona(id, persona),
        (
            StoredId::SystemPrompt(id),
            ImportObject::SystemPrompt(prompt) | ImportObject::ExportedSystemPrompt(prompt),
        ) => replace_system_prompt(db, *id, prompt),
        (StoredId::Preset(PresetKind::Instruct, id), ImportObject::Instruct(preset)) => {
            db.save_preset(*id, preset.as_ref())
        }
        (StoredId::Preset(PresetKind::Context, id), ImportObject::Context(preset)) => {
            db.save_preset(*id, preset)
        }
        (StoredId::Preset(PresetKind::Reasoning, id), ImportObject::Reasoning(preset)) => {
            db.save_preset(*id, preset)
        }
        (StoredId::SamplingPreset(id), ImportObject::Sampling(preset)) => {
            db.save_sampling_preset(*id, &preset.name, &preset.params)
        }
        (StoredId::Macro(name), ImportObject::Macro(stored)) => db.update_macro(name, stored),
        (id, object) => {
            return Err(ImportError::KindMismatch {
                stored: ImportKind::Object(id.kind()),
                item: ImportKind::Object(object.kind()),
            });
        }
    }
    .map_err(|source| storage_error(object, source))
}

fn replace_system_prompt(
    db: &Database,
    id: Uuid,
    prompt: &SystemPromptFile,
) -> Result<(), DbError> {
    let stored = db.load_system_prompt(id)?;
    let name = if stored.builtin {
        &stored.name
    } else {
        &prompt.name
    };
    db.update_system_prompt(id, name, &prompt.content)
}

fn storage_error(object: &ImportObject, source: DbError) -> ImportError {
    ImportError::Storage {
        kind: ImportKind::Object(object.kind()),
        name: object.name().to_owned(),
        source: Box::new(source),
    }
}

/// The outcome of importing one item of a file.
#[derive(Debug)]
pub struct ItemResult {
    pub name: String,
    /// What of the item the file held is not stored, in plain words.
    pub left_out: Option<String>,
    pub outcome: Result<StoredId, ImportError>,
}

/// Imports every item of one file as `admc import` does: only the kinds `admc` offers are
/// detected, an item whose name is taken by a stored item fails, and nothing is ever
/// overwritten. Each item succeeds or fails on its own.
///
/// Errors, before any item is stored, when [`read_file`] does.
pub fn import_without_overwrite(
    db: &Database,
    path: &Path,
    forced: Option<ObjectKind>,
) -> Result<Vec<ItemResult>, ImportError> {
    let read_as = forced.map_or(ReadAs::Detected, |kind| {
        ReadAs::Chosen(ImportKind::Object(kind))
    });
    let path_field = path.display().to_string();
    let parsed = adamantine_core::timed_result!(
        tracing::Level::INFO,
        "import.file",
        path = path_field.as_str(),
        forced = forced.is_some(),
        kind = tracing::field::Empty,
        bytes = tracing::field::Empty
        ; { read_file(path, read_as, ImportSurface::Admc) }
    )?;
    Ok(parsed
        .into_items()
        .into_iter()
        .map(|item| {
            let (left_out, outcome) = match &item {
                ImportItem::Object(object) => (object.left_out(), insert_new(db, object)),
                ImportItem::Theme(_) => (None, Err(ImportError::ThemeNotInDatabase)),
            };
            tracing::debug!(
                kind = %item.kind(),
                result = if outcome.is_ok() { "ok" } else { "error" },
                "import.item"
            );
            ItemResult {
                name: item.name().to_owned(),
                left_out,
                outcome,
            }
        })
        .collect())
}

fn insert_new(db: &Database, object: &ImportObject) -> Result<StoredId, ImportError> {
    if let Some(found) = find(db, object.kind(), object.name())? {
        return Err(ImportError::NameTaken {
            kind: ImportKind::Object(object.kind()),
            name: found.name,
        });
    }
    insert(db, object)
}
