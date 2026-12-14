//! The characters chosen for a session: what the new-chat wizard's character step and the Cast tab
//! of Edit group… choose, and the rules both choose by.

use adamantine_app::characters::LibraryEntry;
use adamantine_app::group_cast::check_distinct_names;
use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{MAX_GROUP_SIZE, MIN_GROUP_SIZE};
use gpui::SharedString;

#[derive(Clone)]
pub(crate) struct CastMember {
    pub(crate) id: CharacterId,
    pub(crate) name: SharedString,
}

/// The chosen characters in the order picked, which is the cast order of a group. It never holds
/// a character twice, nor more than [`MAX_GROUP_SIZE`].
#[derive(Default)]
pub(crate) struct Cast(Vec<CastMember>);

impl Cast {
    /// The cast of a stored group.
    pub(crate) fn stored(members: impl IntoIterator<Item = CastMember>) -> Self {
        Self(members.into_iter().collect())
    }

    pub(crate) fn members(&self) -> &[CastMember] {
        &self.0
    }

    pub(crate) fn ids(&self) -> Vec<CharacterId> {
        self.0.iter().map(|member| member.id.clone()).collect()
    }

    pub(crate) fn contains(&self, id: &CharacterId) -> bool {
        self.0.iter().any(|member| member.id == *id)
    }

    pub(crate) fn is_full(&self) -> bool {
        self.0.len() >= MAX_GROUP_SIZE
    }

    pub(crate) fn is_group(&self) -> bool {
        self.0.len() >= MIN_GROUP_SIZE
    }

    /// Adds `member` at the end, unless the cast is full or has it.
    pub(crate) fn add(&mut self, member: CastMember) {
        if !self.is_full() && !self.contains(&member.id) {
            self.0.push(member);
        }
    }

    pub(crate) fn remove(&mut self, id: &CharacterId) {
        self.0.retain(|member| member.id != *id);
    }

    /// Drops the members that `stored`, every stored character, no longer lists, and takes the
    /// names of the others from it.
    pub(crate) fn relist(&mut self, stored: &[LibraryEntry<CharacterId>]) {
        self.0.retain_mut(|member| {
            let card = stored.iter().find(|card| card.id == member.id);
            if let Some(card) = card {
                member.name = card.name.clone().into();
            }
            card.is_some()
        });
    }

    /// Why the members cannot make a group: two of them share a name.
    pub(crate) fn problem(&self) -> Option<SharedString> {
        check_distinct_names(self.0.iter().map(|member| member.name.as_ref()))
            .err()
            .map(|error| error.to_string().into())
    }
}
