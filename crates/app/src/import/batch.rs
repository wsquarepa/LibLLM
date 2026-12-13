//! The collision rules of a batch the Import view stores together (ADR-0023): an item whose
//! name a stored item or an earlier item of the batch already has is renamed, put in place of the
//! stored item, or skipped, as the user chooses.
//!
//! Names are compared under each kind's own comparison key, the one [`stored::find`] and the theme
//! store compare under, so a name is taken exactly when a stored item would be found by it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use adamantine_core::text::first_free_name;
use adamantine_storage::db::Database;

use super::{ALL_KINDS, ImportError, ImportKind, lookup_error, theme};
use crate::stored;
use crate::theme_store::ThemeStore;

/// What the user chose for an item whose name is taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CollisionChoice {
    /// Store it under its name with the first free number its kind gives it, as
    /// `ImportKind::numbered_name` writes it.
    #[default]
    Rename,
    /// Leave it out of the commit.
    Skip,
    /// Overwrite the stored item that has the name, keeping its identity. Only a name a stored
    /// item has offers it; nothing is stored under a name an earlier item of the batch or a
    /// built-in item takes.
    Replace,
}

/// What has the name an item would be stored under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// A stored item that no earlier item of the batch replaces.
    ByStoredItem,
    /// A built-in item, such as the built-in Light theme, which is read-only and never replaced.
    ByBuiltIn,
    /// An earlier item of the batch, which stores or replaces under that name.
    ByEarlierRow,
}

/// One item of a batch, in batch order, as the collision rules see it.
#[derive(Debug, Clone, Copy)]
pub struct BatchEntry<'a> {
    pub kind: ImportKind,
    pub name: &'a str,
    /// Applies only when the name is taken.
    pub choice: CollisionChoice,
}

/// What committing a batch does with one of its items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Store the item as a new one under `name`. `taken` says what had the item's own name, so
    /// `name` is the renamed one.
    Store {
        name: String,
        taken: Option<Taken>,
    },
    /// Overwrite the stored item that has the item's own name, `name`.
    Replace {
        name: String,
    },
    Skip {
        taken: Taken,
    },
}

impl Resolution {
    /// Whether the item's own name is a stored item's, so Replace is one of its choices.
    pub fn offers_replace(&self) -> bool {
        matches!(
            self,
            Self::Replace { .. }
                | Self::Store {
                    taken: Some(Taken::ByStoredItem),
                    ..
                }
                | Self::Skip {
                    taken: Taken::ByStoredItem
                }
        )
    }
}

/// The comparison keys of the items stored for every import kind, and of the built-in items of
/// the kinds that have them.
#[derive(Debug, Clone, Default)]
pub struct StoredNames {
    stored: HashMap<ImportKind, HashSet<String>>,
    built_in: HashMap<ImportKind, HashSet<String>>,
    /// Why the stored names of a kind could not be read. Only a batch holding an item of that
    /// kind needs them.
    unreadable: HashMap<ImportKind, Arc<ImportError>>,
}

/// The comparison keys the earlier entries of a batch take, per kind, and what each was taken
/// from.
type BatchKeys = HashMap<ImportKind, HashMap<String, Taken>>;

impl StoredNames {
    /// Reads the comparison keys of every kind's stored items: the objects of `db`, and the names
    /// `themes` takes beside its built-in themes. A themes folder that cannot be listed is kept as
    /// [`Self::unreadable`] for themes, so it holds back only a batch that holds a theme.
    ///
    /// Errors when a database kind's stored objects cannot be listed.
    pub fn read(db: &Database, themes: &ThemeStore) -> Result<Self, ImportError> {
        let mut names = Self {
            built_in: HashMap::from([(ImportKind::Theme, theme::built_in_keys(themes))]),
            ..Self::default()
        };
        for kind in ALL_KINDS {
            if let ImportKind::Object(object) = kind {
                let stored = stored::list(db, object).map_err(lookup_error(object))?;
                let keys = stored.iter().map(|stored| kind.name_key(&stored.name));
                names.stored.insert(kind, keys.collect());
            }
        }
        match theme::stored_keys(themes) {
            Ok(keys) => {
                names.stored.insert(ImportKind::Theme, keys);
            }
            Err(error) => {
                let error = Arc::new(ImportError::ThemeNames(error));
                names.unreadable.insert(ImportKind::Theme, error);
            }
        }
        Ok(names)
    }

    /// Why the stored names of `kind` could not be read, when they could not. A batch that holds
    /// an item of `kind` cannot be resolved without them, so it cannot be committed.
    pub fn unreadable(&self, kind: ImportKind) -> Option<&ImportError> {
        self.unreadable.get(&kind).map(Arc::as_ref)
    }

    /// What takes the comparison key `key` of a `kind` among the stored and built-in items.
    fn taken(&self, kind: ImportKind, key: &str) -> Option<Taken> {
        let holds = |keys: &HashMap<ImportKind, HashSet<String>>| {
            keys.get(&kind).is_some_and(|keys| keys.contains(key))
        };
        if holds(&self.built_in) {
            Some(Taken::ByBuiltIn)
        } else if holds(&self.stored) {
            Some(Taken::ByStoredItem)
        } else {
            None
        }
    }
}

/// A batch being resolved: the stored names it is compared against and the keys its entries so
/// far have taken.
pub struct Batch<'a> {
    stored: &'a StoredNames,
    keys: BatchKeys,
}

impl<'a> Batch<'a> {
    pub fn new(stored: &'a StoredNames) -> Self {
        Self {
            stored,
            keys: BatchKeys::new(),
        }
    }

    /// Decides what happens to the next entry of the batch. An entry is taken when a stored or
    /// built-in item of its kind or an earlier stored or replacing entry of the batch has its
    /// comparison key; a skipped entry takes no key. Replace applies only to a name a stored item
    /// has and no earlier entry replaces; otherwise the entry is renamed, as it is by default, so
    /// a choice that no longer applies never destroys anything.
    pub fn resolve(&mut self, entry: BatchEntry<'_>) -> Resolution {
        let stored = self.stored;
        let kind = entry.kind;
        let keys = self.keys.entry(kind).or_default();
        let key = kind.name_key(entry.name);
        // An earlier entry that replaces the stored item takes its key from the batch.
        let taken = keys.get(&key).copied().or_else(|| stored.taken(kind, &key));
        let Some(by) = taken else {
            keys.insert(key, Taken::ByEarlierRow);
            return Resolution::Store {
                name: entry.name.to_owned(),
                taken: None,
            };
        };
        match (entry.choice, by) {
            (CollisionChoice::Skip, _) => Resolution::Skip { taken: by },
            (CollisionChoice::Replace, Taken::ByStoredItem) => {
                keys.insert(key, Taken::ByEarlierRow);
                Resolution::Replace {
                    name: entry.name.to_owned(),
                }
            }
            (CollisionChoice::Rename | CollisionChoice::Replace, _) => {
                let name = free_name(kind, entry.name, |key| {
                    keys.contains_key(key) || stored.taken(kind, key).is_some()
                });
                keys.insert(kind.name_key(&name), Taken::ByEarlierRow);
                Resolution::Store {
                    name,
                    taken: Some(by),
                }
            }
        }
    }
}

/// `name`, or `name` numbered from 2 as `ImportKind::numbered_name` writes it for `kind`,
/// whichever comes first whose comparison key as a `kind` is not `taken`.
fn free_name(kind: ImportKind, name: &str, taken: impl Fn(&str) -> bool) -> String {
    first_free_name(
        name.to_owned(),
        |number| kind.numbered_name(name, number),
        |candidate| taken(&kind.name_key(candidate)),
    )
}
