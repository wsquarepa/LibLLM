//! The collision rules of a batch the Import view stores together (ADR-0023): an item whose
//! name a stored item or an earlier item of the batch already has is renamed or skipped, as the
//! user chooses.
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
    /// Store the item under `name`. `collision` says the item's own name was taken, so `name`
    /// is the renamed one.
    Store {
        name: String,
        collision: bool,
    },
    Skip,
}

/// The comparison keys of the names stored for every import kind.
#[derive(Debug, Clone, Default)]
pub struct StoredNames(HashMap<ImportKind, HashSet<String>>);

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
/// entry is taken when a stored item of its kind or an earlier stored entry of the batch has its
/// comparison key; a skipped entry takes no key.
pub fn resolve(entries: &[BatchEntry<'_>], stored: &StoredNames) -> Vec<Resolution> {
    let mut taken = stored.0.clone();
    entries
        .iter()
        .map(|entry| {
            let kind = entry.kind;
            let keys = taken.entry(kind).or_default();
            let collision = keys.contains(&kind.name_key(entry.name));
            let name = match (collision, entry.choice) {
                (false, _) => entry.name.to_owned(),
                (true, CollisionChoice::Rename) => free_name(kind, entry.name, keys),
                (true, CollisionChoice::Skip) => return Resolution::Skip,
            };
            keys.insert(kind.name_key(&name));
            Resolution::Store { name, collision }
        })
        .collect()
}

/// `name` with the first suffix " (2)", " (3)" and so on whose comparison key as a `kind` is not
/// in `taken`.
fn free_name(kind: ImportKind, name: &str, taken: &HashSet<String>) -> String {
    let mut number = 2_u64;
    loop {
        let candidate = format!("{name} ({number})");
        if !taken.contains(&kind.name_key(&candidate)) {
            return candidate;
        }
        number += 1;
    }
}
