//! The collision rules of a batch the Import view stores together (ADR-0023): an item whose
//! name a stored item or an earlier item of the batch already has is renamed, put in place of the
//! stored item, or skipped, as the user chooses.
//!
//! Names are compared under each kind's own comparison key, which its adapter supplies: the slug
//! while the kind is keyed by slug, the case-folded name after its UUID migration (ADR-0018).
//! So a name is taken exactly when the adapter's "find by name" would find it.

use std::collections::{HashMap, HashSet};

use adamantine_storage::db::Database;

use super::{ALL_KINDS, ImportError, ImportKind, list_names};

/// What the user chose for an item whose name is taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CollisionChoice {
    /// Store it under its name with the first free suffix: " (2)", " (3)" and so on.
    #[default]
    Rename,
    /// Leave it out of the commit.
    Skip,
    /// Overwrite the stored item that has the name, keeping its identity. Only a name a stored
    /// item has offers it; nothing is stored under a name an earlier item of the batch takes.
    Replace,
}

/// What has the name an item would be stored under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// A stored item that no earlier item of the batch replaces.
    ByStoredItem,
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

/// The comparison keys of the names stored for every import kind.
#[derive(Debug, Clone, Default)]
pub struct StoredNames(HashMap<ImportKind, HashSet<String>>);

/// The comparison keys taken so far in a batch of one kind, and what took each.
type TakenKeys = HashMap<String, Taken>;

impl StoredNames {
    /// Reads the stored names of every kind, as their comparison keys.
    ///
    /// Errors when a kind's stored items cannot be listed.
    pub fn read(db: &Database) -> Result<Self, ImportError> {
        ALL_KINDS
            .into_iter()
            .map(|kind| {
                let names = list_names(db, kind)?;
                Ok((kind, names.iter().map(|name| kind.name_key(name)).collect()))
            })
            .collect::<Result<_, ImportError>>()
            .map(Self)
    }
}

/// Decides, in batch order, what happens to each entry: one per entry, in the same order. An
/// entry is taken when a stored item of its kind or an earlier stored or replacing entry of the
/// batch has its comparison key; a skipped entry takes no key. Replace applies only to a name a
/// stored item has and no earlier entry replaces; otherwise the entry is renamed, as it is by
/// default, so a choice that no longer applies never destroys anything.
pub fn resolve(entries: &[BatchEntry<'_>], stored: &StoredNames) -> Vec<Resolution> {
    let mut taken: HashMap<ImportKind, TakenKeys> = stored
        .0
        .iter()
        .map(|(kind, keys)| {
            let keys = keys
                .iter()
                .map(|key| (key.clone(), Taken::ByStoredItem))
                .collect();
            (*kind, keys)
        })
        .collect();
    entries
        .iter()
        .map(|entry| {
            let kind = entry.kind;
            let keys = taken.entry(kind).or_default();
            let key = kind.name_key(entry.name);
            let Some(&by) = keys.get(&key) else {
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
                    let name = free_name(kind, entry.name, keys);
                    keys.insert(kind.name_key(&name), Taken::ByEarlierRow);
                    Resolution::Store {
                        name,
                        taken: Some(by),
                    }
                }
            }
        })
        .collect()
}

/// `name` with the first suffix " (2)", " (3)" and so on whose comparison key as a `kind` is not
/// in `taken`.
fn free_name(kind: ImportKind, name: &str, taken: &TakenKeys) -> String {
    let mut number = 2_u64;
    loop {
        let candidate = format!("{name} ({number})");
        if !taken.contains_key(&kind.name_key(&candidate)) {
            return candidate;
        }
        number += 1;
    }
}
