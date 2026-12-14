//! A group's cast as it is created: the one check of its members and talkativeness that the
//! creation wizard, Edit group… and `admc` share.

use std::collections::{HashMap, HashSet};

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    CharacterAttachment, DEFAULT_TALKATIVENESS, MAX_GROUP_SIZE, MIN_GROUP_SIZE, base_action_value,
};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;

/// Why a cast cannot be a group's.
#[derive(Debug, Error)]
pub enum CastError {
    #[error("a group has {MIN_GROUP_SIZE} to {MAX_GROUP_SIZE} members, not {count}")]
    Size { count: usize },
    #[error("no character has the id {id}")]
    UnknownCharacter { id: CharacterId },
    #[error("{name:?} is a deleted character, so it cannot join a group")]
    DeletedCharacter { name: String },
    #[error("two members of the group are named {name:?}; choose characters with distinct names")]
    DuplicateName { name: String },
    #[error("talkativeness is given for {name:?}, who is not in the group: {cast}")]
    UnknownTalkativeness { name: String, cast: String },
    #[error("the talkativeness of {name:?} must be a finite number from 0 to 1, not {value}")]
    NotFiniteTalkativeness { name: String, value: f32 },
    #[error(
        "talkativeness is given twice for one member, as {first:?} and {second:?}; give it once"
    )]
    DuplicateTalkativeness { first: String, second: String },
    #[error(transparent)]
    Storage(DbError),
}

impl CastError {
    /// Whether the cast was refused as one no group may have, rather than left unchecked
    /// because a card could not be read.
    pub fn is_refusal(&self) -> bool {
        !matches!(self, Self::Storage(_))
    }
}

/// Errors with [`CastError::DuplicateName`], which gives the later name, when two of `names` are the
/// same in any case.
pub fn check_distinct_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<(), CastError> {
    let mut taken = HashSet::new();
    for name in names {
        if !taken.insert(folded_name(name)) {
            return Err(CastError::DuplicateName {
                name: name.to_owned(),
            });
        }
    }
    Ok(())
}

/// The cast of a new group of `members`, in order, each with the talkativeness `talkativeness`
/// gives under its name (compared in any case), clamped into 0 to 1, or
/// [`DEFAULT_TALKATIVENESS`], and the action value a member starts with: 1 / talkativeness.
///
/// Errors with [`CastError::Size`] for fewer than two or more than eight members,
/// [`CastError::UnknownCharacter`] or [`CastError::DeletedCharacter`] for a member that is not a
/// live card, [`CastError::DuplicateName`] when two members share a name in any case,
/// [`CastError::UnknownTalkativeness`] for a talkativeness whose name no member has,
/// [`CastError::NotFiniteTalkativeness`] for an infinite or NaN one,
/// [`CastError::DuplicateTalkativeness`] for two names that differ only in case, and
/// [`CastError::Storage`] when a card cannot be read. The talkativeness names are checked in
/// sorted order, so the same input always gives the same error.
pub fn validate_cast(
    db: &Database,
    members: &[CharacterId],
    talkativeness: &HashMap<String, f32>,
) -> Result<Vec<CharacterAttachment>, CastError> {
    if !(MIN_GROUP_SIZE..=MAX_GROUP_SIZE).contains(&members.len()) {
        return Err(CastError::Size {
            count: members.len(),
        });
    }
    let mut names = Vec::with_capacity(members.len());
    for id in members {
        let card = db.resolve_character(id).map_err(|error| match error {
            DbError::NotFound { .. } => CastError::UnknownCharacter { id: id.clone() },
            other => CastError::Storage(other),
        })?;
        if card.deleted {
            return Err(CastError::DeletedCharacter { name: card.name });
        }
        names.push(card.name);
    }
    check_distinct_names(names.iter().map(String::as_str))?;
    let mut sorted: Vec<(&String, &f32)> = talkativeness.iter().collect();
    sorted.sort_unstable_by_key(|(name, _)| *name);
    let mut given: HashMap<String, (&String, f32)> = HashMap::new();
    for (name, value) in sorted {
        if !names
            .iter()
            .any(|member| folded_name(member) == folded_name(name))
        {
            return Err(CastError::UnknownTalkativeness {
                name: name.clone(),
                cast: names.join(", "),
            });
        }
        if !value.is_finite() {
            return Err(CastError::NotFiniteTalkativeness {
                name: name.clone(),
                value: *value,
            });
        }
        if let Some((first, _)) = given.insert(folded_name(name), (name, value.clamp(0.0, 1.0))) {
            return Err(CastError::DuplicateTalkativeness {
                first: first.clone(),
                second: name.clone(),
            });
        }
    }
    Ok(members
        .iter()
        .zip(&names)
        .map(|(id, name)| {
            let talkativeness = given
                .get(&folded_name(name))
                .map_or(DEFAULT_TALKATIVENESS, |(_, value)| *value);
            CharacterAttachment {
                id: id.clone(),
                talkativeness,
                action_points: base_action_value(talkativeness),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use adamantine_core::character::{CharacterCard, CharacterId};
    use adamantine_storage::db::Database;

    use super::*;

    struct Library {
        _dir: tempfile::TempDir,
        db: Database,
    }

    fn library() -> Library {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        Library { _dir: dir, db }
    }

    fn card(db: &Database, name: &str) -> CharacterId {
        db.insert_character(&CharacterCard {
            name: name.to_owned(),
            ..CharacterCard::default()
        })
        .unwrap()
    }

    fn talkativeness(pairs: &[(&str, f32)]) -> HashMap<String, f32> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), *value))
            .collect()
    }

    #[test]
    fn a_valid_cast_is_returned_in_order_with_talkativeness_clamped_and_fresh_action_values() {
        let Library { _dir, db } = library();
        let members = [card(&db, "Alice"), card(&db, "Bob"), card(&db, "Carol")];

        let cast = validate_cast(
            &db,
            &members,
            &talkativeness(&[("alice", 2.0), ("BOB", -1.0)]),
        )
        .unwrap();

        let got: Vec<(CharacterId, f32, f32)> = cast
            .iter()
            .map(|m| (m.id.clone(), m.talkativeness, m.action_points))
            .collect();
        assert_eq!(
            got,
            [
                (members[0].clone(), 1.0, 1.0),
                (members[1].clone(), 0.0, f32::INFINITY),
                (members[2].clone(), 0.5, 2.0),
            ]
        );
    }

    #[test]
    fn a_cast_of_fewer_than_two_or_more_than_eight_is_refused() {
        let Library { _dir, db } = library();
        let nine: Vec<CharacterId> = (0..9).map(|i| card(&db, &format!("C{i}"))).collect();

        for members in [&nine[..1], &nine[..]] {
            let error = validate_cast(&db, members, &HashMap::new()).unwrap_err();
            assert!(
                matches!(error, CastError::Size { count } if count == members.len()),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_member_that_is_not_a_live_card_is_refused() {
        let Library { _dir, mut db } = library();
        let alice = card(&db, "Alice");
        let gone = card(&db, "Gone");
        db.delete_character(&gone).unwrap();
        let unknown = CharacterId::generate();

        let deleted = validate_cast(&db, &[alice.clone(), gone], &HashMap::new()).unwrap_err();
        let missing = validate_cast(&db, &[alice, unknown.clone()], &HashMap::new()).unwrap_err();

        assert!(
            matches!(&deleted, CastError::DeletedCharacter { name } if name == "Gone"),
            "{deleted:?}"
        );
        assert!(
            matches!(&missing, CastError::UnknownCharacter { id } if *id == unknown),
            "{missing:?}"
        );
    }

    #[test]
    fn two_members_sharing_a_name_in_any_case_are_refused() {
        let Library { _dir, db } = library();
        let alice = card(&db, "Alice");

        let error = validate_cast(&db, &[alice.clone(), alice], &HashMap::new()).unwrap_err();

        assert!(
            matches!(&error, CastError::DuplicateName { name } if name == "Alice"),
            "{error:?}"
        );
    }

    #[test]
    fn talkativeness_for_a_name_outside_the_cast_or_not_finite_is_refused() {
        let Library { _dir, db } = library();
        let members = [card(&db, "Alice"), card(&db, "Bob")];

        let ghost = validate_cast(&db, &members, &talkativeness(&[("ghost", 0.5)])).unwrap_err();
        let infinite =
            validate_cast(&db, &members, &talkativeness(&[("bob", f32::INFINITY)])).unwrap_err();
        let nan = validate_cast(&db, &members, &talkativeness(&[("bob", f32::NAN)])).unwrap_err();

        assert!(
            matches!(&ghost, CastError::UnknownTalkativeness { name, .. } if name == "ghost"),
            "{ghost:?}"
        );
        for error in [infinite, nan] {
            assert!(
                matches!(&error, CastError::NotFiniteTalkativeness { name, .. } if name == "bob"),
                "{error:?}"
            );
        }
    }

    #[test]
    fn talkativeness_given_twice_for_one_member_in_different_cases_is_refused() {
        let Library { _dir, db } = library();
        let members = [card(&db, "Alice"), card(&db, "Bob")];

        let error = validate_cast(&db, &members, &talkativeness(&[("bob", 0.2), ("BOB", 0.9)]))
            .unwrap_err();

        assert!(
            matches!(
                &error,
                CastError::DuplicateTalkativeness { first, second } if first == "BOB" && second == "bob"
            ),
            "{error:?}"
        );
    }
}
