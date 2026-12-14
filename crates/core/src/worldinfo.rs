//! World info / lorebook types with keyword-triggered entry activation.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::character::slugify;
use crate::identity::migrated_id;
use crate::redact::JsonError;

/// The kind World books are migrated under: a 3.x book stored under slug `s` was given
/// [`migrated_id`]`(WORLDBOOK_KIND, s)`, the slug taken verbatim. Stored slugs were the 3.x primary
/// key, so the UUIDs are distinct.
pub const WORLDBOOK_KIND: &str = "worldbook";

/// The migrated World book among `stored` that the 3.x name `legacy_name` names: the book whose
/// stored slug is the name itself, else the one whose stored slug is the name's 3.x slug. 3.x
/// stored a book's slug or its name wherever it referred to it, and its file-to-database tool
/// stored raw file stems as slugs, so the exact match is tried first.
pub fn legacy_worldbook_id(legacy_name: &str, stored: &HashSet<Uuid>) -> Option<Uuid> {
    [legacy_name.to_owned(), slugify(legacy_name)]
        .iter()
        .map(|slug| migrated_id(WORLDBOOK_KIND, slug))
        .find(|id| stored.contains(id))
}

/// The World book one entry of the `config.toml` `worldbooks` list names: the entry itself when
/// it is a UUID, otherwise a 3.x name the config rewrite after the migration has not replaced
/// yet, resolved among the `stored` books by [`legacy_worldbook_id`]. `None` for a name that
/// names none of them.
pub fn configured_worldbook_id(entry: &str, stored: &HashSet<Uuid>) -> Option<Uuid> {
    match Uuid::parse_str(entry) {
        Ok(id) => Some(id),
        Err(_) => legacy_worldbook_id(entry, stored),
    }
}

/// Whether one of the `config.toml` `worldbooks` `entries` is a 3.x name rather than a UUID,
/// which only a list the config rewrite after the migration has not replaced yet holds.
pub fn names_legacy_worldbooks<S: AsRef<str>>(entries: &[S]) -> bool {
    entries
        .iter()
        .any(|entry| Uuid::parse_str(entry.as_ref()).is_err())
}

/// The `config.toml` `worldbooks` `entries` resolved among the `stored` books by
/// [`configured_worldbook_id`]: the books they name, each once, in order, and the entries that
/// name none. A list of UUIDs alone needs no `stored` books.
pub fn resolve_configured_worldbooks<'a, S: AsRef<str>>(
    entries: &'a [S],
    stored: &HashSet<Uuid>,
) -> (Vec<Uuid>, Vec<&'a str>) {
    let mut ids = Vec::new();
    let mut unresolved = Vec::new();
    for entry in entries.iter().map(AsRef::as_ref) {
        match configured_worldbook_id(entry, stored) {
            Some(id) if !ids.contains(&id) => ids.push(id),
            Some(_) => {}
            None => unresolved.push(entry),
        }
    }
    (ids, unresolved)
}

/// A named collection of lorebook entries with keyword-activated content injection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldBook {
    pub name: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Names the entry in the app and is never sent to the model. Normalized JSON without a title
    /// reads as empty.
    #[serde(default)]
    pub title: String,
    pub keys: Vec<String>,
    pub secondary_keys: Vec<String>,
    pub selective: bool,
    pub content: String,
    pub constant: bool,
    pub enabled: bool,
    pub order: i64,
    pub depth: usize,
    pub case_sensitive: bool,
}

impl Entry {
    /// An entry with the defaults a new one starts from: no title, keys or content, not
    /// selective, not constant, enabled, order 10, depth 4 and not case-sensitive.
    pub fn blank() -> Self {
        Self {
            title: String::new(),
            keys: Vec::new(),
            secondary_keys: Vec::new(),
            selective: false,
            content: String::new(),
            constant: false,
            enabled: true,
            order: 10,
            depth: 4,
            case_sensitive: false,
        }
    }

    /// Whether no turn can activate the entry: it is not constant, and it either has no
    /// non-empty primary key or a depth of 0, which scans no messages. This matches
    /// [`scan_runtime_entries`], and ignores `enabled`, which the editor shows on its own.
    pub fn never_activates(&self) -> bool {
        !self.constant && (self.depth == 0 || self.keys.iter().all(String::is_empty))
    }
}

#[derive(Deserialize)]
struct RawWorldBook {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scan_depth: Option<usize>,
    #[serde(deserialize_with = "entries_in_file_order")]
    entries: Vec<RawEntry>,
}

/// Reads the legacy `entries` object as its values in the order the file lists them. A hash map
/// would list them in an order that differs on every run, and that order breaks ties between
/// entries of equal `order`.
fn entries_in_file_order<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<RawEntry>, D::Error> {
    struct InFileOrder;

    impl<'de> serde::de::Visitor<'de> for InFileOrder {
        type Value = Vec<RawEntry>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object of entries")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::new();
            while let Some((_, entry)) = map.next_entry::<serde::de::IgnoredAny, RawEntry>()? {
                entries.push(entry);
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(InFileOrder)
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    comment: Option<String>,
    #[serde(default)]
    key: Option<Vec<String>>,
    #[serde(default)]
    keys: Option<Vec<String>>,
    #[serde(default)]
    keysecondary: Option<Vec<String>>,
    #[serde(default)]
    secondary_keys: Option<Vec<String>>,
    #[serde(default)]
    selective: Option<bool>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    constant: Option<bool>,
    #[serde(default)]
    disable: Option<bool>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    order: Option<i64>,
    #[serde(default)]
    depth: Option<usize>,
    #[serde(default, alias = "caseSensitive")]
    case_sensitive: Option<bool>,
}

const DEFAULT_SCAN_DEPTH: usize = 4;

/// Error returned when parsing a worldbook from JSON fails.
#[derive(Debug, thiserror::Error)]
pub enum ParseWorldBookError {
    #[error("failed to parse World book JSON")]
    Json(#[source] JsonError),
}

impl From<serde_json::Error> for ParseWorldBookError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.into())
    }
}

/// A World book read from a file, and what of the file it leaves out.
#[derive(Clone, Debug)]
pub struct ParsedWorldBook {
    pub book: WorldBook,
    pub left_out: LeftOutEntries,
}

/// How many entries of a file its World book does not hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOutEntries {
    pub disabled: usize,
    /// Enabled entries without content.
    pub empty: usize,
}

/// Parses a worldbook from JSON, accepting both the normalized format and the SillyTavern legacy format.
///
/// Normalized books keep every entry, disabled ones included, so the editor can re-enable
/// them. Legacy books leave out disabled and empty-content entries, which are counted, and title
/// each entry with its `comment`. Uses `fallback_name` when the legacy JSON does not include a `name` field.
pub fn parse_worldbook_json(
    contents: &str,
    fallback_name: &str,
) -> Result<ParsedWorldBook, ParseWorldBookError> {
    crate::timed_result!(tracing::Level::INFO, "worldinfo.parse", bytes = contents.len() ; {
        if let Ok(normalized) = serde_json::from_str::<WorldBook>(contents) {
            tracing::info!(
                phase = "normalized",
                entry_count = normalized.entries.len(),
                fallback_name_used = false,
                "worldinfo.parse"
            );
            return Ok(ParsedWorldBook {
                book: normalized,
                left_out: LeftOutEntries::default(),
            });
        }

        let raw: RawWorldBook = serde_json::from_str(contents)?;

        let fallback_name_used = raw.name.is_none();
        let name = raw
            .name
            .unwrap_or_else(|| fallback_name.to_owned());

        let scan_depth = raw.scan_depth.unwrap_or(DEFAULT_SCAN_DEPTH);
        let mut left_out = LeftOutEntries::default();

        let mut entries: Vec<Entry> = raw
            .entries
            .into_iter()
            .map(|raw_entry| {
                let keys = raw_entry.keys.or(raw_entry.key).unwrap_or_default();
                let secondary_keys = raw_entry
                    .secondary_keys
                    .or(raw_entry.keysecondary)
                    .unwrap_or_default();
                let enabled = raw_entry
                    .enabled
                    .unwrap_or_else(|| !raw_entry.disable.unwrap_or(false));

                Entry {
                    title: raw_entry.comment.unwrap_or_default(),
                    keys,
                    secondary_keys,
                    selective: raw_entry.selective.unwrap_or(false),
                    content: raw_entry.content.unwrap_or_default(),
                    constant: raw_entry.constant.unwrap_or(false),
                    enabled,
                    order: raw_entry.order.unwrap_or(10),
                    depth: raw_entry.depth.unwrap_or(scan_depth),
                    case_sensitive: raw_entry.case_sensitive.unwrap_or(false),
                }
            })
            .filter(|entry| {
                if !entry.enabled {
                    left_out.disabled += 1;
                } else if entry.content.is_empty() {
                    left_out.empty += 1;
                }
                entry.enabled && !entry.content.is_empty()
            })
            .collect();

        entries.sort_by_key(|e| e.order);
        tracing::info!(
            phase = "legacy",
            entry_count = entries.len(),
            disabled_count = left_out.disabled,
            empty_count = left_out.empty,
            fallback_name_used = fallback_name_used,
            scan_depth = scan_depth,
            "worldinfo.parse"
        );
        Ok(ParsedWorldBook {
            book: WorldBook { name, entries },
            left_out,
        })
    })
}

/// The normalized JSON of `book`: its name and every entry, titles and disabled entries
/// included, with no UUID. [`parse_worldbook_json`] reads it back unchanged, and detects it as a
/// World book by its `entries` field.
pub fn serialize_worldbook_json(book: &WorldBook) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(book)
}

/// A worldbook entry whose keywords matched the recent message window.
pub struct ActivatedEntry {
    /// The entry's position in its book's list, disabled entries included.
    pub index: usize,
    pub content: String,
    pub depth: usize,
    pub order: i64,
}

/// Pre-processed worldbook with case-normalized keys for efficient repeated scanning.
#[derive(Clone)]
pub struct RuntimeWorldBook {
    entries: Vec<RuntimeEntry>,
}

#[derive(Clone)]
struct RuntimeEntry {
    index: usize,
    primary_keys: Vec<String>,
    secondary_keys: Vec<String>,
    content: String,
    selective: bool,
    constant: bool,
    order: i64,
    depth: usize,
    case_sensitive: bool,
}

impl RuntimeWorldBook {
    /// Builds the scan-ready form of `worldbook`, dropping disabled entries so they never activate.
    pub fn from_worldbook(worldbook: &WorldBook) -> Self {
        let entries: Vec<RuntimeEntry> = worldbook
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.enabled)
            .map(|(index, entry)| RuntimeEntry {
                index,
                primary_keys: if entry.case_sensitive {
                    entry.keys.clone()
                } else {
                    entry.keys.iter().map(|key| key.to_lowercase()).collect()
                },
                secondary_keys: if entry.case_sensitive {
                    entry.secondary_keys.clone()
                } else {
                    entry
                        .secondary_keys
                        .iter()
                        .map(|key| key.to_lowercase())
                        .collect()
                },
                content: entry.content.clone(),
                selective: entry.selective,
                constant: entry.constant,
                order: entry.order,
                depth: entry.depth,
                case_sensitive: entry.case_sensitive,
            })
            .collect();

        let case_sensitive_count = entries.iter().filter(|e| e.case_sensitive).count();
        let constant_count = entries.iter().filter(|e| e.constant).count();
        tracing::info!(
            phase = "build",
            entry_count = entries.len(),
            case_sensitive_count = case_sensitive_count,
            constant_count = constant_count,
            "worldinfo.runtime"
        );

        Self { entries }
    }
}

/// Scans recent messages against a runtime worldbook and returns all activated entries.
///
/// Constant entries are always included. Non-constant entries activate when at least one
/// primary key matches within the entry's depth window. Selective entries additionally
/// require all secondary keys to match.
pub fn scan_runtime_entries(
    worldbook: &RuntimeWorldBook,
    messages: &[&str],
) -> Vec<ActivatedEntry> {
    let _span = tracing::info_span!(
        "worldinfo.scan",
        message_count = messages.len(),
        entry_count = worldbook.entries.len()
    )
    .entered();
    let mut activated: Vec<ActivatedEntry> = Vec::new();
    let mut constant_activated = 0usize;
    let mut keyword_activated = 0usize;
    let mut case_sensitive_windows: std::collections::HashMap<usize, String> =
        std::collections::HashMap::new();
    let mut case_insensitive_windows: std::collections::HashMap<usize, String> =
        std::collections::HashMap::new();

    for entry in &worldbook.entries {
        if entry.constant {
            activated.push(ActivatedEntry {
                index: entry.index,
                content: entry.content.clone(),
                depth: entry.depth,
                order: entry.order,
            });
            constant_activated += 1;
            continue;
        }

        let haystack = if entry.case_sensitive {
            case_sensitive_windows
                .entry(entry.depth)
                .or_insert_with(|| build_window(messages, entry.depth))
        } else {
            case_insensitive_windows
                .entry(entry.depth)
                .or_insert_with(|| build_window(messages, entry.depth).to_lowercase())
        };

        let primary_match = entry.primary_keys.iter().any(|k| {
            if k.is_empty() {
                return false;
            }
            haystack.contains(k)
        });

        if !primary_match {
            continue;
        }

        if entry.selective && !entry.secondary_keys.is_empty() {
            let secondary_match = entry.secondary_keys.iter().all(|k| {
                if k.is_empty() {
                    return true;
                }
                haystack.contains(k)
            });
            if !secondary_match {
                continue;
            }
        }

        activated.push(ActivatedEntry {
            index: entry.index,
            content: entry.content.clone(),
            depth: entry.depth,
            order: entry.order,
        });
        keyword_activated += 1;
    }

    activated.sort_by_key(|e| e.order);
    tracing::info!(
        phase = "done",
        activated = activated.len(),
        constant_activated = constant_activated,
        keyword_activated = keyword_activated,
        "worldinfo.scan"
    );
    activated
}

fn build_window(messages: &[&str], depth: usize) -> String {
    messages[messages.len().saturating_sub(depth)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_entries_of_equal_order_keep_the_order_of_the_file() {
        let entries: Vec<String> = (0..40)
            .rev()
            .map(|n| format!(r#""{n}": {{"key": ["k"], "content": "c{n}"}}"#))
            .collect();
        let json = format!(
            r#"{{"name": "Lore", "entries": {{{}}}}}"#,
            entries.join(",")
        );

        let book = parse_worldbook_json(&json, "fallback").unwrap().book;

        let contents: Vec<&str> = book.entries.iter().map(|e| e.content.as_str()).collect();
        let expected: Vec<String> = (0..40).rev().map(|n| format!("c{n}")).collect();
        assert_eq!(contents, expected);
    }

    #[test]
    fn serialized_json_parses_back_with_every_field() {
        let book = WorldBook {
            name: "Atlas".to_owned(),
            entries: vec![
                Entry {
                    title: "Harbour".to_owned(),
                    keys: vec!["harbour".to_owned()],
                    secondary_keys: vec!["moon".to_owned()],
                    selective: true,
                    content: "Gulls.".to_owned(),
                    constant: true,
                    enabled: false,
                    order: -3,
                    depth: 7,
                    case_sensitive: true,
                },
                Entry::blank(),
            ],
        };

        let json = serialize_worldbook_json(&book).unwrap();
        let parsed = parse_worldbook_json(&json, "fallback").unwrap().book;

        assert_eq!(parsed.name, book.name);
        assert_eq!(parsed.entries, book.entries);
    }

    #[test]
    fn a_3x_name_names_the_book_stored_under_it_before_the_book_stored_under_its_slug() {
        // UUIDv5 of `worldbook:<slug>` in ADR-0018's namespace, computed outside this codebase.
        let my_lore_exact = Uuid::parse_str("1bd04abd-6c33-5bd5-ad6d-505863e2c91b").unwrap();
        let my_lore_slug = Uuid::parse_str("fd7dae52-4fb3-539a-b7fa-9b366a903f04").unwrap();
        assert_eq!(migrated_id(WORLDBOOK_KIND, "My Lore"), my_lore_exact);
        assert_eq!(migrated_id(WORLDBOOK_KIND, "my-lore"), my_lore_slug);

        let both = HashSet::from([my_lore_exact, my_lore_slug]);
        let slug_only = HashSet::from([my_lore_slug]);
        assert_eq!(legacy_worldbook_id("My Lore", &both), Some(my_lore_exact));
        assert_eq!(
            legacy_worldbook_id("My Lore", &slug_only),
            Some(my_lore_slug)
        );
        assert_eq!(legacy_worldbook_id("Other", &both), None);
        assert_eq!(
            configured_worldbook_id("fd7dae52-4fb3-539a-b7fa-9b366a903f04", &HashSet::new()),
            Some(my_lore_slug)
        );
        assert_eq!(
            configured_worldbook_id("my lore", &slug_only),
            Some(my_lore_slug)
        );
    }

    #[test]
    fn a_configured_list_resolves_each_book_once_and_reports_the_names_that_name_none() {
        let my_lore = Uuid::parse_str("fd7dae52-4fb3-539a-b7fa-9b366a903f04").unwrap();
        let other = Uuid::parse_str("0b9e4c2a-6f1d-4e8b-9a35-2c7d1f0e8b64").unwrap();
        let uuids = [other.to_string(), my_lore.to_string()];
        assert!(!names_legacy_worldbooks(&uuids));
        assert_eq!(
            resolve_configured_worldbooks(&uuids, &HashSet::new()),
            (vec![other, my_lore], vec![])
        );

        let mixed = ["my lore", "Missing", "fd7dae52-4fb3-539a-b7fa-9b366a903f04"];
        assert!(names_legacy_worldbooks(&mixed));
        assert_eq!(
            resolve_configured_worldbooks(&mixed, &HashSet::from([my_lore])),
            (vec![my_lore], vec!["Missing"])
        );
    }

    fn make_entry(keys: Vec<&str>, content: &str) -> Entry {
        Entry {
            title: String::new(),
            keys: keys.into_iter().map(String::from).collect(),
            secondary_keys: Vec::new(),
            selective: false,
            content: content.to_string(),
            constant: false,
            enabled: true,
            order: 0,
            depth: 4,
            case_sensitive: false,
        }
    }

    fn make_constant_entry(content: &str) -> Entry {
        Entry {
            title: String::new(),
            keys: Vec::new(),
            secondary_keys: Vec::new(),
            selective: false,
            content: content.to_string(),
            constant: true,
            enabled: true,
            order: 0,
            depth: 4,
            case_sensitive: false,
        }
    }

    fn make_worldbook(name: &str, entries: Vec<Entry>) -> WorldBook {
        WorldBook {
            name: name.to_string(),
            entries,
        }
    }

    #[test]
    fn keyword_scanning() {
        let entries = vec![
            make_entry(vec!["dragon"], "Fire creature"),
            make_entry(vec!["elf"], "Pointy ears"),
        ];
        let wb = make_worldbook("Lore", entries);
        let runtime = RuntimeWorldBook::from_worldbook(&wb);

        let messages = vec!["I saw a dragon in the sky"];
        let activated = scan_runtime_entries(&runtime, &messages);

        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].content, "Fire creature");
    }

    #[test]
    fn selective_entries() {
        let selective_entry = Entry {
            title: String::new(),
            keys: vec!["king".to_string()],
            secondary_keys: vec!["castle".to_string()],
            selective: true,
            content: "The king lives in the castle".to_string(),
            constant: false,
            enabled: true,
            order: 0,
            depth: 4,
            case_sensitive: false,
        };
        let wb = make_worldbook("Selective", vec![selective_entry]);
        let runtime = RuntimeWorldBook::from_worldbook(&wb);

        let only_primary = vec!["The king walked through town"];
        let activated = scan_runtime_entries(&runtime, &only_primary);
        assert!(
            activated.is_empty(),
            "should not activate with only primary key"
        );

        let both_keys = vec!["The king returned to the castle"];
        let activated = scan_runtime_entries(&runtime, &both_keys);
        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].content, "The king lives in the castle");
    }

    #[test]
    fn constant_entries() {
        let entries = vec![
            make_constant_entry("Always present lore"),
            make_entry(vec!["specific"], "Only when matched"),
        ];
        let wb = make_worldbook("Mixed", entries);
        let runtime = RuntimeWorldBook::from_worldbook(&wb);

        let messages = vec!["No keywords here"];
        let activated = scan_runtime_entries(&runtime, &messages);

        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].content, "Always present lore");
    }

    #[test]
    fn disabled_entries_do_not_activate() {
        let mut keyword = make_entry(vec!["trigger"], "Disabled keyword lore");
        keyword.enabled = false;
        let mut constant = make_constant_entry("Disabled constant lore");
        constant.enabled = false;
        let mut wb = make_worldbook("Disabled", vec![keyword, constant]);
        let messages = vec!["This message contains the trigger word"];

        let activated = scan_runtime_entries(&RuntimeWorldBook::from_worldbook(&wb), &messages);
        assert!(activated.is_empty(), "disabled entries must not activate");

        wb.entries.iter_mut().for_each(|e| e.enabled = true);
        let activated = scan_runtime_entries(&RuntimeWorldBook::from_worldbook(&wb), &messages);
        let mut contents: Vec<&str> = activated.iter().map(|a| a.content.as_str()).collect();
        contents.sort_unstable();
        assert_eq!(
            contents,
            vec!["Disabled constant lore", "Disabled keyword lore"]
        );
    }

    #[test]
    fn case_sensitivity() {
        let case_sensitive = Entry {
            title: String::new(),
            keys: vec!["Dragon".to_string()],
            secondary_keys: Vec::new(),
            selective: false,
            content: "Case sensitive entry".to_string(),
            constant: false,
            enabled: true,
            order: 0,
            depth: 4,
            case_sensitive: true,
        };
        let case_insensitive = Entry {
            title: String::new(),
            keys: vec!["Elf".to_string()],
            secondary_keys: Vec::new(),
            selective: false,
            content: "Case insensitive entry".to_string(),
            constant: false,
            enabled: true,
            order: 0,
            depth: 4,
            case_sensitive: false,
        };
        let wb = make_worldbook("Case", vec![case_sensitive, case_insensitive]);
        let runtime = RuntimeWorldBook::from_worldbook(&wb);

        let messages = vec!["I saw a dragon and an elf"];
        let activated = scan_runtime_entries(&runtime, &messages);

        assert_eq!(
            activated.len(),
            1,
            "only case-insensitive should match lowercase"
        );
        assert_eq!(activated[0].content, "Case insensitive entry");
    }

    #[test]
    fn entry_ordering() {
        let entries = vec![
            {
                let mut e = make_entry(vec!["a"], "Order 30");
                e.order = 30;
                e
            },
            {
                let mut e = make_entry(vec!["a"], "Order 10");
                e.order = 10;
                e
            },
            {
                let mut e = make_entry(vec!["a"], "Order 20");
                e.order = 20;
                e
            },
        ];
        let wb = make_worldbook("Ordered", entries);
        let runtime = RuntimeWorldBook::from_worldbook(&wb);

        let messages = vec!["Message about a"];
        let activated = scan_runtime_entries(&runtime, &messages);

        assert_eq!(activated.len(), 3);
        assert_eq!(activated[0].content, "Order 10");
        assert_eq!(activated[1].content, "Order 20");
        assert_eq!(activated[2].content, "Order 30");
    }

    #[test]
    fn depth_filtering() {
        let mut shallow = make_entry(vec!["keyword"], "Shallow (depth 1)");
        shallow.depth = 1;

        let mut deep = make_entry(vec!["keyword"], "Deep (depth 4)");
        deep.depth = 4;

        let wb = make_worldbook("Depth", vec![shallow, deep]);
        let runtime = RuntimeWorldBook::from_worldbook(&wb);

        let messages = vec![
            "Old message without keyword",
            "Another old message",
            "Still old",
            "Recent message with keyword",
        ];
        let activated = scan_runtime_entries(&runtime, &messages);

        assert_eq!(
            activated.len(),
            2,
            "both entries should match since keyword is in recent message"
        );

        let far_messages = vec![
            "Message with keyword here",
            "Nothing relevant",
            "Nothing relevant",
            "Nothing relevant",
        ];
        let activated = scan_runtime_entries(&runtime, &far_messages);

        let contents: Vec<&str> = activated.iter().map(|a| a.content.as_str()).collect();
        assert_eq!(
            contents,
            vec!["Deep (depth 4)"],
            "only the deep entry's window reaches the oldest message"
        );
    }

    #[test]
    fn parse_legacy_format() {
        let legacy_json = serde_json::json!({
            "entries": {
                "0": {
                    "key": ["dragon", "wyrm"],
                    "keysecondary": ["fire"],
                    "content": "Dragons breathe fire.",
                    "disable": false,
                    "order": 5,
                    "depth": 4
                }
            }
        });

        let wb = parse_worldbook_json(&legacy_json.to_string(), "test-wb")
            .unwrap()
            .book;
        assert_eq!(wb.name, "test-wb");
        assert_eq!(wb.entries.len(), 1);
        let entry = &wb.entries[0];
        assert_eq!(entry.keys, vec!["dragon", "wyrm"]);
        assert_eq!(entry.secondary_keys, vec!["fire"]);
        assert_eq!(entry.content, "Dragons breathe fire.");
        assert!(entry.enabled);
    }

    #[test]
    fn parse_direct_worldbook_format() {
        let direct_json = serde_json::json!({
            "name": "Direct Format WB",
            "entries": [
                {
                    "keys": ["sword", "blade"],
                    "secondary_keys": [],
                    "selective": false,
                    "content": "A sharp weapon.",
                    "constant": false,
                    "enabled": true,
                    "order": 5,
                    "depth": 4,
                    "case_sensitive": false
                }
            ]
        });

        let wb = parse_worldbook_json(&direct_json.to_string(), "fallback")
            .unwrap()
            .book;
        assert_eq!(wb.name, "Direct Format WB");
        assert_eq!(wb.entries.len(), 1);
        let entry = &wb.entries[0];
        assert_eq!(entry.keys, vec!["sword", "blade"]);
        assert_eq!(entry.content, "A sharp weapon.");
        assert!(!entry.constant);
        assert!(entry.enabled);
    }

    #[test]
    fn build_window_fewer_messages_than_depth() {
        let messages = vec!["hello", "world"];
        let window = build_window(&messages, 5);
        assert_eq!(window, "hello\nworld");
    }

    #[test]
    fn an_entry_that_is_not_constant_never_activates_without_a_key_or_a_depth() {
        let keyed = |keys: &[&str], depth: usize, constant: bool| Entry {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            depth,
            constant,
            ..Entry::blank()
        };

        assert!(!keyed(&["sword"], 4, false).never_activates());
        assert!(keyed(&[], 4, false).never_activates());
        assert!(keyed(&[""], 4, false).never_activates());
        assert!(keyed(&["sword"], 0, false).never_activates());
        assert!(!keyed(&[], 0, true).never_activates());
        assert_eq!(Entry::blank().order, 10);
        assert_eq!(Entry::blank().depth, 4);
    }
}
