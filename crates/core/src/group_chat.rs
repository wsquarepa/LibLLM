//! A group chat's cast and its speaker modes, as pure functions over the cast and the round.
//!
//! # Action value
//!
//! Each member has a talkativeness (its speed) and an action value (`action_points`, a
//! historical name): its time until its next automatic turn, lower being sooner. In Action value
//! mode the member with the lowest action value among those still eligible speaks; the turn takes
//! that member's action value in time, so every other member's action value advances by it, and
//! the speaker's becomes its base action value, `BASE_ACTION_VALUE_NUMERATOR / talkativeness`
//! ([`ActionValueChange::Turn`]). A user message renormalises the action values so the lowest is
//! zero, which keeps their magnitude bounded ([`ActionValueChange::Renormalise`]).
//!
//! # Round
//!
//! Each member speaks at most once automatically per round. The round, the set of members who
//! spoke in it, is kept in memory by whoever runs the turn chain and never stored.

use std::collections::{BTreeMap, HashSet};

use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};

use crate::character::CharacterId;
use crate::session::{Message, Role};

/// The fewest members a group has.
pub const MIN_GROUP_SIZE: usize = 2;

pub const MAX_GROUP_SIZE: usize = 8;
pub const DEFAULT_TALKATIVENESS: f32 = 0.5;
/// SPD-to-period scaling constant. Mirrors HSR's `Base AV = 10000 / SPD`, scaled to
/// our (talkativeness ∈ [0, 1]) range: with `numerator = 1`, a character at
/// talkativeness 1.0 (the cap) has base AV 1.0; at 0.5, base AV 2.0; at 1/6, base AV 6.
pub const BASE_ACTION_VALUE_NUMERATOR: f32 = 1.0;

/// Talkativeness slider granularity for a group of `character_count` members: two notches
/// per character. A two-character chat gets four notches; a full eight-character group gets
/// sixteen. Notch 0 always mutes the character entirely.
pub fn talkativeness_notches(character_count: usize) -> u8 {
    (character_count.saturating_mul(2)).min(u8::MAX as usize) as u8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterAttachment {
    pub id: CharacterId,
    pub talkativeness: f32,
    /// Action value (HSR-style): time until this character's next turn. Lower = sooner.
    /// Stored under the legacy column name `action_points` for back-compat; semantics
    /// is action value, not action points. Migration v8 resets this column to zero on
    /// upgrade, so any old AP-threshold values do not contaminate the new ordering.
    pub action_points: f32,
}

impl CharacterAttachment {
    pub fn new(id: CharacterId) -> Self {
        Self {
            id,
            talkativeness: DEFAULT_TALKATIVENESS,
            action_points: 0.0,
        }
    }
}

/// Every member's action value from before a group turn, keyed by card UUID, as the reply it
/// produced records it (`pre_turn_action_points`).
///
/// It is stored as a JSON object from card UUID to action value. A finite value is a JSON number,
/// the shape the identity migration wrote; JSON has no number for the values that are not finite,
/// such as a muted member's infinite one, so those are the strings `"Infinity"`, `"-Infinity"`
/// and `"NaN"`. A snapshot written by 3.x or 4.0 holds `null` for a muted member instead, which
/// decodes as positive infinity.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionValueSnapshot(BTreeMap<CharacterId, f32>);

/// An action value as a snapshot stores it.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredActionValue {
    Finite(f32),
    NotFinite(NotFiniteActionValue),
    /// What 3.x and 4.0 stored for a muted member: serde_json writes every value that is not
    /// finite as `null`, and positive infinity is the only one their engine produced.
    LegacyMuted,
}

#[derive(Serialize, Deserialize)]
enum NotFiniteActionValue {
    Infinity,
    #[serde(rename = "-Infinity")]
    NegativeInfinity,
    NaN,
}

impl StoredActionValue {
    fn of(value: f32) -> Self {
        if value.is_finite() {
            Self::Finite(value)
        } else if value.is_nan() {
            Self::NotFinite(NotFiniteActionValue::NaN)
        } else if value > 0.0 {
            Self::NotFinite(NotFiniteActionValue::Infinity)
        } else {
            Self::NotFinite(NotFiniteActionValue::NegativeInfinity)
        }
    }

    fn value(self) -> f32 {
        match self {
            Self::Finite(value) => value,
            Self::NotFinite(NotFiniteActionValue::Infinity) => f32::INFINITY,
            Self::NotFinite(NotFiniteActionValue::NegativeInfinity) => f32::NEG_INFINITY,
            Self::NotFinite(NotFiniteActionValue::NaN) => f32::NAN,
            Self::LegacyMuted => f32::INFINITY,
        }
    }
}

/// A stored snapshot that is not a JSON object from card UUID to action value.
#[derive(Debug, thiserror::Error)]
#[error("the action value snapshot {stored} is not an object of action values by card UUID")]
pub struct ActionValueSnapshotError {
    stored: String,
    #[source]
    source: serde_json::Error,
}

impl ActionValueSnapshot {
    /// The action values `members` hold now.
    pub fn of(members: &[CharacterAttachment]) -> Self {
        Self(
            members
                .iter()
                .map(|member| (member.id.clone(), member.action_points))
                .collect(),
        )
    }

    /// The action value the snapshot holds for `member`, `None` when it holds none.
    pub fn get(&self, member: &CharacterId) -> Option<f32> {
        self.0.get(member).copied()
    }

    /// The snapshot as it is stored, described on [`ActionValueSnapshot`].
    #[expect(
        clippy::expect_used,
        reason = "a map from UUID strings to numbers and plain strings always serializes"
    )]
    pub fn encode(&self) -> String {
        let stored: BTreeMap<&CharacterId, StoredActionValue> = self
            .0
            .iter()
            .map(|(member, value)| (member, StoredActionValue::of(*value)))
            .collect();
        serde_json::to_string(&stored).expect("the snapshot serializes")
    }

    /// The snapshot `stored` holds, in the form [`Self::encode`] writes or with a legacy `null`
    /// value. Errors with [`ActionValueSnapshotError`] when it is neither, such as a value that is
    /// a string other than the three [`Self::encode`] writes.
    pub fn decode(stored: &str) -> Result<Self, ActionValueSnapshotError> {
        let values: BTreeMap<CharacterId, StoredActionValue> = serde_json::from_str(stored)
            .map_err(|source| ActionValueSnapshotError {
                stored: stored.to_owned(),
                source,
            })?;
        Ok(Self(
            values
                .into_iter()
                .map(|(member, value)| (member, value.value()))
                .collect(),
        ))
    }
}

/// Computes a character's base action value (time until their next turn after they
/// just acted). Mirrors HSR: faster characters (higher talkativeness) have shorter
/// periods. A talkativeness of 0 returns `f32::INFINITY`, meaning the character is
/// muted and will never be chosen by the turn-order engine.
pub fn base_action_value(talkativeness: f32) -> f32 {
    if talkativeness <= 0.0 {
        f32::INFINITY
    } else {
        BASE_ACTION_VALUE_NUMERATOR / talkativeness
    }
}

/// Snaps a talkativeness value to the nearest notch in `[0, notches]` for a slider with
/// the given total notch count.
pub fn talkativeness_to_notch(talkativeness: f32, notches: u8) -> u8 {
    let scaled = (talkativeness.clamp(0.0, 1.0) * notches as f32).round();
    (scaled as u8).min(notches)
}

/// Converts a notch index back into the canonical talkativeness f32 (notch/notches) for a
/// slider with the given total notch count. A zero-notch slider maps everything to 0.0.
pub fn notch_to_talkativeness(notch: u8, notches: u8) -> f32 {
    if notches == 0 {
        return 0.0;
    }
    let n = notch.min(notches);
    n as f32 / notches as f32
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMode {
    #[default]
    ActionValue,
    RoundRobin,
    WeightedRandom,
    Directed,
}

impl ChatMode {
    /// Whether the mode takes talkativeness into account when it picks a speaker. Round robin
    /// and Directed ignore it.
    pub fn uses_talkativeness(&self) -> bool {
        match self {
            Self::ActionValue | Self::WeightedRandom => true,
            Self::RoundRobin | Self::Directed => false,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ActionValue => "action-value",
            Self::RoundRobin => "round-robin",
            Self::WeightedRandom => "weighted-random",
            Self::Directed => "directed",
        }
    }

    pub fn as_db_str(&self) -> &'static str {
        match self {
            Self::ActionValue => "action_value",
            Self::RoundRobin => "round_robin",
            Self::WeightedRandom => "weighted_random",
            Self::Directed => "directed",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "action_value" => Some(Self::ActionValue),
            "round_robin" => Some(Self::RoundRobin),
            "weighted_random" => Some(Self::WeightedRandom),
            "directed" => Some(Self::Directed),
            _ => None,
        }
    }
}

/// How close two action values are to count as a tie, absorbing the rounding of repeated advances.
const ACTION_VALUE_TIE: f32 = 1e-5;

/// The time one turn chain gives the members to speak in Action value mode, measured from its first
/// reply: that reply is always allowed and not charged, and each later one only while its turn fits
/// in what is left.
pub const DEFAULT_TURN_TIME_BUDGET: f32 = 1.0;

/// The members who spoke automatically in the current round, by card UUID.
pub type Round = HashSet<CharacterId>;

/// The members a speaker mode may choose from for the next turn, each with its weight in the
/// draw, and the time that turn takes. Never empty.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidates {
    first: (CharacterId, f32),
    rest: Vec<(CharacterId, f32)>,
    elapsed: f32,
}

impl Candidates {
    /// `members` with their weights, `None` when there are none.
    fn new(members: Vec<(CharacterId, f32)>, elapsed: f32) -> Option<Self> {
        let mut members = members.into_iter();
        let first = members.next()?;
        Some(Self {
            first,
            rest: members.collect(),
            elapsed,
        })
    }

    fn members(&self) -> impl Iterator<Item = &(CharacterId, f32)> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// The candidate most likely to be drawn: the heaviest, and of equally heavy ones the first
    /// in cast order. It is the one a draw always gives when there is a single candidate.
    pub fn likely(&self) -> &CharacterId {
        let mut likely = &self.first;
        for member in &self.rest {
            if member.1 > likely.1 {
                likely = member;
            }
        }
        &likely.0
    }

    /// One candidate drawn at random in proportion to its weight.
    pub fn draw(&self, rng: &mut impl Rng) -> &CharacterId {
        let total: f32 = self.members().map(|(_, weight)| weight).sum();
        let mut roll = rng.random::<f32>() * total;
        let mut drawn = &self.first;
        for member in self.members() {
            drawn = member;
            if roll < member.1 {
                break;
            }
            roll -= member.1;
        }
        &drawn.0
    }

    /// The time the turn takes: in Action value mode the candidates' action value, by which every
    /// other member advances, and otherwise zero.
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }
}

/// Who `mode` may choose to speak next in a group whose members are `cast`, in cast order, when
/// `round` holds those who already spoke automatically in this round and `branch` is the branch
/// path the reply follows. `None` when no member is eligible, and always for Directed.
///
/// - Action value: the members with the lowest finite action value, equally likely; a tie is
///   broken at random.
/// - Weighted random: every member, weighted by talkativeness.
/// - Round robin: the member after the most recent assistant speaker on `branch` who is in the
///   cast, in cast order and wrapping, or the first member when no reply on `branch` is by a
///   member. Members who spoke this round are passed over.
///
/// A member who spoke this round is never a candidate, and in Action value and Weighted random
/// neither is a member of talkativeness 0 or less, whatever its action value. Forcing a speaker
/// is not a speaker mode's choice, so it ignores all of this.
pub fn speaker_candidates(
    cast: &[CharacterAttachment],
    mode: ChatMode,
    round: &Round,
    branch: &[&Message],
) -> Option<Candidates> {
    let unspoken = || cast.iter().filter(|member| !round.contains(&member.id));
    let voiced = || unspoken().filter(|member| member.talkativeness > 0.0);
    match mode {
        ChatMode::Directed => None,
        ChatMode::WeightedRandom => Candidates::new(
            voiced()
                .map(|member| (member.id.clone(), member.talkativeness))
                .collect(),
            0.0,
        ),
        ChatMode::ActionValue => {
            let lowest = voiced()
                .map(|member| member.action_points)
                .filter(|value| value.is_finite())
                .reduce(f32::min)?;
            Candidates::new(
                voiced()
                    .filter(|member| (member.action_points - lowest).abs() < ACTION_VALUE_TIE)
                    .map(|member| (member.id.clone(), 1.0))
                    .collect(),
                lowest,
            )
        }
        ChatMode::RoundRobin => {
            let after = branch
                .iter()
                .rev()
                .filter(|message| message.role == Role::Assistant)
                .filter_map(|message| message.speaker.as_ref())
                .find_map(|speaker| cast.iter().position(|member| member.id == *speaker))
                .map_or(0, |position| position + 1);
            let next = cast
                .iter()
                .cycle()
                .skip(after)
                .take(cast.len())
                .find(|member| !round.contains(&member.id))?;
            Candidates::new(vec![(next.id.clone(), 1.0)], 0.0)
        }
    }
}

/// A change to every member's action value, stored with the message it comes with.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionValueChange {
    /// A user message: every finite action value goes down by the lowest, which becomes zero.
    Renormalise,
    /// `speaker` took an automatic turn lasting `elapsed` ([`Candidates::elapsed`]): every other
    /// member's action value goes down by it, and the speaker's becomes its base action value.
    Turn { speaker: CharacterId, elapsed: f32 },
    /// A retried reply: every member the snapshot holds gets back the action value it records,
    /// matched by card UUID; a member it does not hold keeps theirs. A member the snapshot
    /// records as muted (an infinite value) who has been unmuted since starts afresh at their
    /// base action value instead, since an infinite value would keep them from ever being chosen.
    Restore(ActionValueSnapshot),
}

impl ActionValueChange {
    /// Applies the change to the action values of `cast`. An infinite action value stays as it
    /// is; a member not in `cast` is passed over.
    pub fn apply(&self, cast: &mut [CharacterAttachment]) {
        match self {
            Self::Renormalise => {
                let Some(lowest) = cast
                    .iter()
                    .map(|member| member.action_points)
                    .filter(|value| value.is_finite())
                    .reduce(f32::min)
                else {
                    return;
                };
                for member in cast.iter_mut() {
                    member.action_points -= lowest;
                }
            }
            Self::Turn { speaker, elapsed } => {
                for member in cast.iter_mut() {
                    if member.id == *speaker {
                        member.action_points = base_action_value(member.talkativeness);
                    } else {
                        member.action_points -= elapsed;
                    }
                }
            }
            Self::Restore(snapshot) => {
                for member in cast.iter_mut() {
                    let Some(value) = snapshot.get(&member.id) else {
                        continue;
                    };
                    member.action_points = if value.is_infinite() && member.talkativeness > 0.0 {
                        base_action_value(member.talkativeness)
                    } else {
                        value
                    };
                }
            }
        }
    }
}

/// Converts a character card's scenario string into a session-owned `Option<String>`.
///
/// Returns `None` when `scenario` is empty or whitespace-only, matching the session's
/// convention that `scenario = None` means "no scenario set". The caller owns the
/// returned string; subsequent edits to the card do not affect the session.
pub fn inherit_card_scenario(scenario: &str) -> Option<String> {
    if scenario.trim().is_empty() {
        None
    } else {
        Some(scenario.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;
    use crate::preset::InstructPreset;
    use crate::session::{Message, MessageTree, Role, Session};

    /// The id of the test character labelled `label`, the same for the same label.
    fn id(label: &str) -> CharacterId {
        CharacterId::from_uuid(uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            label.as_bytes(),
        ))
    }

    fn att(label: &str, talk: f32, ap: f32) -> CharacterAttachment {
        CharacterAttachment {
            id: id(label),
            talkativeness: talk,
            action_points: ap,
        }
    }

    fn reply(speaker: &str) -> Message {
        Message {
            speaker: Some(id(speaker)),
            ..Message::new(Role::Assistant, "...".to_owned())
        }
    }

    fn candidates(
        cast: &[CharacterAttachment],
        mode: ChatMode,
        spoke: &[&str],
        branch: &[Message],
    ) -> Option<Candidates> {
        let round: Round = spoke.iter().map(|label| id(label)).collect();
        let branch: Vec<&Message> = branch.iter().collect();
        speaker_candidates(cast, mode, &round, &branch)
    }

    /// The only member `mode` can choose, panicking when there is not exactly one.
    fn only(candidates: Option<Candidates>) -> CharacterId {
        let candidates = candidates.expect("a member is eligible");
        assert!(candidates.rest.is_empty(), "one candidate: {candidates:?}");
        candidates.likely().clone()
    }

    /// How often each member of `cast` is drawn in 3000 draws.
    fn draws(candidates: &Candidates, cast: &[CharacterAttachment]) -> Vec<u32> {
        let mut rng = StdRng::seed_from_u64(7);
        let mut counts = vec![0; cast.len()];
        for _ in 0..3000 {
            let drawn = candidates.draw(&mut rng);
            counts[cast.iter().position(|m| m.id == *drawn).unwrap()] += 1;
        }
        counts
    }

    #[test]
    fn action_value_chooses_the_lowest_action_value_and_takes_that_long() {
        let cast = [att("a", 0.5, 2.0), att("b", 0.5, 0.5)];

        let chosen = candidates(&cast, ChatMode::ActionValue, &[], &[]).unwrap();

        assert_eq!(chosen.likely(), &id("b"));
        assert_eq!(chosen.elapsed(), 0.5);
    }

    #[test]
    fn action_value_breaks_a_tie_at_random() {
        let cast = [att("a", 0.5, 1.0), att("b", 0.5, 1.0), att("c", 0.5, 2.0)];

        let tied = candidates(&cast, ChatMode::ActionValue, &[], &[]).unwrap();
        let counts = draws(&tied, &cast);

        assert_eq!(tied.likely(), &id("a"), "the first in cast order");
        assert!(counts[0] > 1200 && counts[1] > 1200, "{counts:?}");
        assert_eq!(counts[2], 0);
    }

    #[test]
    fn action_value_never_chooses_a_muted_member_even_at_the_lowest_value() {
        let cast = [att("muted", 0.0, 0.0), att("b", 0.5, 3.0)];

        assert_eq!(
            only(candidates(&cast, ChatMode::ActionValue, &[], &[])),
            id("b")
        );
    }

    #[test]
    fn weighted_random_draws_in_proportion_to_talkativeness_and_never_a_muted_member() {
        let cast = [
            att("a", 0.25, 0.0),
            att("b", 0.75, 0.0),
            att("muted", 0.0, 0.0),
        ];

        let weighted = candidates(&cast, ChatMode::WeightedRandom, &[], &[]).unwrap();
        let counts = draws(&weighted, &cast);

        assert_eq!(weighted.likely(), &id("b"));
        assert!(counts[1] > counts[0] * 2, "{counts:?}");
        assert_eq!(counts[2], 0, "{counts:?}");
        assert_eq!(weighted.elapsed(), 0.0);
    }

    #[test]
    fn with_everyone_muted_no_member_is_eligible_in_action_value_or_weighted_random() {
        let cast = [att("a", 0.0, 0.0), att("b", 0.0, f32::INFINITY)];

        for mode in [ChatMode::ActionValue, ChatMode::WeightedRandom] {
            assert_eq!(candidates(&cast, mode, &[], &[]), None, "{mode:?}");
        }
    }

    #[test]
    fn a_member_who_spoke_this_round_is_passed_over_in_every_mode() {
        let cast = [att("a", 1.0, 0.0), att("b", 0.5, 4.0)];

        for mode in [
            ChatMode::ActionValue,
            ChatMode::WeightedRandom,
            ChatMode::RoundRobin,
        ] {
            assert_eq!(
                only(candidates(&cast, mode, &["a"], &[])),
                id("b"),
                "{mode:?}"
            );
            assert_eq!(candidates(&cast, mode, &["a", "b"], &[]), None, "{mode:?}");
        }
    }

    #[test]
    fn directed_never_chooses() {
        let cast = [att("a", 1.0, 0.0), att("b", 1.0, 0.0)];

        assert_eq!(candidates(&cast, ChatMode::Directed, &[], &[]), None);
    }

    #[test]
    fn round_robin_starts_with_the_first_member_when_no_member_has_replied() {
        let cast = [att("a", 0.5, 9.0), att("b", 0.5, 0.0)];
        let branch = [Message::new(Role::User, "hi".to_owned())];

        assert_eq!(
            only(candidates(&cast, ChatMode::RoundRobin, &[], &branch)),
            id("a")
        );
    }

    #[test]
    fn round_robin_follows_the_most_recent_speaker_on_the_branch_in_cast_order() {
        let cast = [att("a", 0.5, 0.0), att("b", 0.5, 0.0), att("c", 0.5, 0.0)];
        let user = Message::new(Role::User, "hi".to_owned());

        let after_b = [reply("a"), user.clone(), reply("b"), user.clone()];
        let after_c = [reply("c"), user.clone()];

        assert_eq!(
            only(candidates(&cast, ChatMode::RoundRobin, &[], &after_b)),
            id("c")
        );
        assert_eq!(
            only(candidates(&cast, ChatMode::RoundRobin, &[], &after_c)),
            id("a"),
            "wraps to the first member"
        );
    }

    #[test]
    fn round_robin_looks_past_a_speaker_who_left_the_cast() {
        let cast = [att("a", 0.5, 0.0), att("b", 0.5, 0.0)];
        let branch = [reply("a"), reply("gone")];

        assert_eq!(
            only(candidates(&cast, ChatMode::RoundRobin, &[], &branch)),
            id("b")
        );
    }

    #[test]
    fn round_robin_chooses_a_muted_member_in_turn() {
        let cast = [att("a", 0.0, f32::INFINITY), att("b", 0.0, f32::INFINITY)];

        assert_eq!(
            only(candidates(&cast, ChatMode::RoundRobin, &[], &[reply("b")])),
            id("a")
        );
    }

    #[test]
    fn a_turn_resets_the_speaker_to_its_base_action_value_and_advances_everyone_else() {
        let mut cast = [
            att("a", 0.5, 0.5),
            att("b", 0.25, 2.0),
            att("muted", 0.0, f32::INFINITY),
        ];

        ActionValueChange::Turn {
            speaker: id("a"),
            elapsed: 0.5,
        }
        .apply(&mut cast);

        let values: Vec<f32> = cast.iter().map(|m| m.action_points).collect();
        assert_eq!(values, [2.0, 1.5, f32::INFINITY]);
    }

    #[test]
    fn renormalising_makes_the_lowest_finite_action_value_zero() {
        let mut cast = [
            att("a", 0.5, 4.0),
            att("b", 0.5, 2.5),
            att("muted", 0.0, f32::INFINITY),
        ];

        ActionValueChange::Renormalise.apply(&mut cast);

        let values: Vec<f32> = cast.iter().map(|m| m.action_points).collect();
        assert_eq!(values, [1.5, 0.0, f32::INFINITY]);
    }

    /// The speakers of `rounds` turn chains in Action value mode, each after a user message,
    /// with the time budget and one turn per member per round.
    fn action_value_chains(
        cast: &mut [CharacterAttachment],
        rounds: usize,
    ) -> Vec<Vec<CharacterId>> {
        let mut rng = StdRng::seed_from_u64(0);
        (0..rounds)
            .map(|_| {
                ActionValueChange::Renormalise.apply(cast);
                let mut round = Round::new();
                let mut budget = DEFAULT_TURN_TIME_BUDGET;
                let mut spoke = Vec::new();
                while let Some(next) = speaker_candidates(cast, ChatMode::ActionValue, &round, &[])
                {
                    if !spoke.is_empty() && next.elapsed() > budget {
                        break;
                    }
                    let speaker = next.draw(&mut rng).clone();
                    if !spoke.is_empty() {
                        budget -= next.elapsed();
                    }
                    ActionValueChange::Turn {
                        speaker: speaker.clone(),
                        elapsed: next.elapsed(),
                    }
                    .apply(cast);
                    round.insert(speaker.clone());
                    spoke.push(speaker);
                }
                spoke
            })
            .collect()
    }

    #[test]
    fn over_many_messages_members_speak_in_proportion_to_talkativeness() {
        let mut cast = [
            att("a", 1.0, 1.0),
            att("b", 0.5, 2.0),
            att("c", 1.0 / 6.0, 6.0),
        ];

        let chains = action_value_chains(&mut cast, 120);

        let count = |label: &str| chains.iter().flatten().filter(|s| **s == id(label)).count();
        let (a, b, c) = (count("a"), count("b"), count("c"));
        assert!(a >= 100, "{a} {b} {c}");
        assert!(b > c * 2 && b < a, "{a} {b} {c}");
        let finite_max = cast.iter().map(|m| m.action_points).fold(0.0_f32, f32::max);
        assert!(finite_max < 7.5, "action values stay bounded: {finite_max}");
    }

    #[test]
    fn base_action_value_inverse_of_talkativeness() {
        assert!((base_action_value(1.0) - 1.0).abs() < 1e-5);
        assert!((base_action_value(0.5) - 2.0).abs() < 1e-5);
        let one_sixth = 1.0_f32 / 6.0;
        assert!((base_action_value(one_sixth) - 6.0).abs() < 1e-5);
    }

    #[test]
    fn base_action_value_zero_talkativeness_is_infinite() {
        assert_eq!(base_action_value(0.0), f32::INFINITY);
        assert_eq!(base_action_value(-0.1), f32::INFINITY);
    }

    #[test]
    fn notch_round_trip_is_stable() {
        for character_count in 2..=MAX_GROUP_SIZE {
            let notches = talkativeness_notches(character_count);
            for n in 0..=notches {
                let t = notch_to_talkativeness(n, notches);
                assert_eq!(
                    talkativeness_to_notch(t, notches),
                    n,
                    "notch {n}/{notches} did not round-trip"
                );
            }
        }
    }

    #[test]
    fn talkativeness_notches_is_two_per_character() {
        assert_eq!(talkativeness_notches(2), 4);
        assert_eq!(talkativeness_notches(MAX_GROUP_SIZE), 16);
    }

    #[test]
    fn chat_mode_serde_all_variants() {
        for (mode, label) in [
            (ChatMode::ActionValue, "\"action_value\""),
            (ChatMode::RoundRobin, "\"round_robin\""),
            (ChatMode::WeightedRandom, "\"weighted_random\""),
            (ChatMode::Directed, "\"directed\""),
        ] {
            let s = serde_json::to_string(&mode).unwrap();
            assert_eq!(s, label);
            let back: ChatMode = serde_json::from_str(&s).unwrap();
            assert_eq!(back, mode);
        }
    }

    #[test]
    fn chat_mode_default_is_action_value() {
        assert_eq!(ChatMode::default(), ChatMode::ActionValue);
    }

    #[test]
    fn character_attachment_serde_round_trip() {
        let a = CharacterAttachment {
            id: id("alice"),
            talkativeness: 0.7,
            action_points: 0.3,
        };
        let s = serde_json::to_string(&a).unwrap();
        let back: CharacterAttachment = serde_json::from_str(&s).unwrap();
        assert_eq!(back.id, id("alice"));
        assert!((back.talkativeness - 0.7).abs() < f32::EPSILON);
        assert!((back.action_points - 0.3).abs() < f32::EPSILON);
    }

    #[test]
    fn chat_mode_db_str_round_trip() {
        for v in [
            ChatMode::ActionValue,
            ChatMode::RoundRobin,
            ChatMode::WeightedRandom,
            ChatMode::Directed,
        ] {
            assert_eq!(ChatMode::from_db_str(v.as_db_str()), Some(v));
        }
        assert_eq!(ChatMode::from_db_str("bogus"), None);
    }

    #[test]
    fn a_restore_gives_a_member_unmuted_since_the_snapshot_a_fresh_action_value() {
        let snapshot = ActionValueSnapshot::of(&[
            att("a", 0.0, f32::INFINITY),
            att("b", 0.0, f32::INFINITY),
            att("c", 0.5, 0.25),
        ]);
        // Since then a was unmuted at talkativeness 0.5, b stayed muted, and c spoke.
        let mut cast = [
            att("a", 0.5, 7.0),
            att("b", 0.0, f32::INFINITY),
            att("c", 0.5, 2.0),
        ];

        ActionValueChange::Restore(snapshot).apply(&mut cast);

        let values: Vec<f32> = cast.iter().map(|member| member.action_points).collect();
        assert_eq!(values, [2.0, f32::INFINITY, 0.25]);
    }

    #[test]
    fn a_snapshot_keeps_a_muted_members_infinite_action_value() {
        let members = [att("a", 0.5, 0.25), att("b", 0.0, f32::INFINITY)];

        let snapshot = ActionValueSnapshot::of(&members);
        let decoded = ActionValueSnapshot::decode(&snapshot.encode()).unwrap();

        assert_eq!(decoded, snapshot);
        assert_eq!(decoded.get(&id("a")), Some(0.25));
        assert_eq!(decoded.get(&id("b")), Some(f32::INFINITY));
    }

    #[test]
    fn a_snapshot_of_finite_values_is_a_json_object_of_numbers() {
        let encoded = ActionValueSnapshot::of(&[att("a", 0.5, 0.25)]).encode();

        assert_eq!(encoded, format!("{{\"{}\":0.25}}", id("a")));
    }

    #[test]
    fn a_snapshot_as_the_identity_migration_wrote_it_decodes() {
        let stored = format!("{{\"{}\": 0.5, \"{}\": 0.75}}", id("a"), id("b"));

        let decoded = ActionValueSnapshot::decode(&stored).unwrap();

        assert_eq!(
            [
                decoded.get(&id("a")),
                decoded.get(&id("b")),
                decoded.get(&id("c"))
            ],
            [Some(0.5), Some(0.75), None]
        );
    }

    #[test]
    fn a_legacy_null_action_value_decodes_as_a_muted_members_infinite_one() {
        let stored = format!("{{\"{}\": 0.5, \"{}\": null}}", id("a"), id("b"));

        let decoded = ActionValueSnapshot::decode(&stored).unwrap();

        assert_eq!(decoded.get(&id("a")), Some(0.5));
        assert_eq!(decoded.get(&id("b")), Some(f32::INFINITY));
    }

    #[test]
    fn a_snapshot_that_is_not_an_object_of_action_values_is_refused() {
        for stored in ["[1]", "{\"a\": \"soon\"}"] {
            let error = ActionValueSnapshot::decode(stored).unwrap_err();
            assert!(error.to_string().contains(stored), "{error}");
        }
    }

    #[test]
    fn inherit_card_scenario_returns_some_for_non_empty() {
        assert_eq!(
            inherit_card_scenario("Templated."),
            Some("Templated.".to_owned())
        );
    }

    #[test]
    fn inherit_card_scenario_returns_none_for_whitespace_only() {
        assert_eq!(inherit_card_scenario("   \n  "), None);
    }

    #[test]
    fn build_turn_prompt_historical_messages_retain_speaker_prefix() {
        let mut tree = MessageTree::new();
        let user_id = tree.push(None, Message::new(Role::User, "Hi group".to_owned()));
        let mut assistant_msg = Message::new(Role::Assistant, "Alice: Hello there.".to_owned());
        assistant_msg.speaker = Some(id("alice"));
        tree.push(Some(user_id), assistant_msg);

        let session = Session {
            characters: vec![
                CharacterAttachment::new(id("alice")),
                CharacterAttachment::new(id("bob")),
            ],
            tree,
            ..Session::default()
        };

        let template = InstructPreset::default();
        let messages = session.tree.branch_path();
        let rendered = template.render(&messages, None);

        assert!(
            rendered.contains("Alice: Hello there."),
            "rendered prompt must contain the speaker prefix for historical messages; got: {rendered}"
        );
    }
}
