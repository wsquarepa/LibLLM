//! The collision rules of a batch the Import view stores together (ADR-0023): an item whose
//! name a stored item or an earlier item of the batch already has is renamed or skipped, as the
//! user chooses.
//!
//! Names are compared case-insensitively against the stored names [`list_names`] gives. A
//! slug-keyed kind also refuses a name that only shares a stored item's slug ("Ada-Lovelace"
//! beside "Ada Lovelace"); such an item fails at its commit with the adapter's reason instead.
//! That ceiling goes away with each kind's UUID migration (ADR-0018).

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

/// The names stored for every import kind, lowercased for comparison.
#[derive(Debug, Clone, Default)]
pub struct StoredNames(HashMap<ImportKind, HashSet<String>>);

impl StoredNames {
    /// Reads the stored names of every kind.
    ///
    /// Errors when a kind's stored items cannot be listed.
    pub fn read(db: &Database) -> Result<Self, ImportError> {
        ALL_KINDS
            .into_iter()
            .map(|kind| {
                let names = list_names(db, kind)?;
                Ok((kind, names.iter().map(|name| name.to_lowercase()).collect()))
            })
            .collect::<Result<_, ImportError>>()
            .map(Self)
    }
}

/// Decides, in batch order, what happens to each entry: one per entry, in the same order. An
/// entry is taken when a stored item of its kind or an earlier stored entry of the batch has its
/// name; a skipped entry takes no name.
pub fn resolve(entries: &[BatchEntry<'_>], stored: &StoredNames) -> Vec<Resolution> {
    let mut taken = stored.0.clone();
    entries
        .iter()
        .map(|entry| {
            let names = taken.entry(entry.kind).or_default();
            let collision = names.contains(&entry.name.to_lowercase());
            let name = match (collision, entry.choice) {
                (false, _) => entry.name.to_owned(),
                (true, CollisionChoice::Rename) => free_name(entry.name, names),
                (true, CollisionChoice::Skip) => return Resolution::Skip,
            };
            names.insert(name.to_lowercase());
            Resolution::Store { name, collision }
        })
        .collect()
}

/// `name` with the first suffix " (2)", " (3)" and so on that no name in `taken` has.
fn free_name(name: &str, taken: &HashSet<String>) -> String {
    let mut number = 2_u64;
    loop {
        let candidate = format!("{name} ({number})");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        number += 1;
    }
}
