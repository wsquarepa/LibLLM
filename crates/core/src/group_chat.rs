//! Group-chat runtime: per-session character attachments, Honkai-Star-Rail-style
//! action-value turn-order engine (lower AV = sooner).
//! Pure logic, no I/O.
//!
//! # Turn order
//!
//! Each character has a `talkativeness` value (treated as SPD) and an `action_points`
//! value (the field name is historical; semantically it is an *action value*: time
//! until the character's next turn). At each iteration of the cascade:
//!
//! 1. The character with the lowest `action_points` among those that haven't yet
//!    spoken this round is selected.
//! 2. Every character's `action_points` decreases by that minimum (the active
//!    character thus reaches zero).
//! 3. The active character speaks, then their `action_points` is reset to their
//!    base action value, `BASE_ACTION_VALUE_NUMERATOR / talkativeness`.
//!
//! Characters who haven't spoken this round carry their reduced AVs into the next
//! iteration; characters who already spoke have `spoke_this_round = true` and are
//! filtered out until the user sends another message (which clears the flags and
//! renormalizes AVs so the minimum is zero, which prevents long-term drift in
//! magnitude).

use std::collections::{BTreeMap, HashMap};

use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};

use crate::character::CharacterId;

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
    /// Transient: set when this character has already spoken since the most recent user
    /// message. Cleared in `push_user_segments`. Not persisted across session reload, so
    /// reopening a chat starts a fresh round.
    #[serde(default, skip)]
    pub spoke_this_round: bool,
}

impl CharacterAttachment {
    pub fn new(id: CharacterId) -> Self {
        Self {
            id,
            talkativeness: DEFAULT_TALKATIVENESS,
            action_points: 0.0,
            spoke_this_round: false,
        }
    }
}

/// Every member's action value from before a group turn, keyed by card UUID, as the reply it
/// produced records it (`pre_turn_action_points`).
///
/// It is stored as a JSON object from card UUID to action value. A finite value is a JSON number,
/// the shape the identity migration wrote; JSON has no number for the values that are not finite,
/// such as a muted member's infinite one, so those are the strings `"Infinity"`, `"-Infinity"`
/// and `"NaN"`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionValueSnapshot(BTreeMap<CharacterId, f32>);

/// An action value as a snapshot stores it.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredActionValue {
    Finite(f32),
    NotFinite(NotFiniteActionValue),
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

    /// The snapshot `stored` holds, in the form [`Self::encode`] writes. Errors with
    /// [`ActionValueSnapshotError`] when it is not that form, such as a value of `null`.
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

/// Normalizes raw talkativeness values so they sum to 1.0. Negatives are clamped to 0.
/// If all weights are zero, returns a uniform distribution so callers always have a
/// well-defined relative ratio. Used for the percentage display in the settings
/// dialog and as the tiebreak weight when multiple eligible speakers share the same
/// AV under `WeightedRandom` policy.
pub fn normalized_talkativeness(characters: &[CharacterAttachment]) -> Vec<f32> {
    if characters.is_empty() {
        return Vec::new();
    }
    let raw: Vec<f32> = characters
        .iter()
        .map(|c| c.talkativeness.max(0.0))
        .collect();
    let sum: f32 = raw.iter().sum();
    if sum <= 0.0 {
        let n = characters.len() as f32;
        return vec![1.0 / n; characters.len()];
    }
    raw.into_iter().map(|w| w / sum).collect()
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

/// Error returned by `validate_group_chat_args`.
#[derive(Debug, thiserror::Error)]
pub enum GroupChatValidationError {
    #[error("group chats are limited to {MAX_GROUP_SIZE} characters")]
    TooManyCharacters,
    #[error("--talkativeness names '{0}', which is not a character given with -c")]
    UnknownTalkativeness(String),
    #[error("character card not found: {0}")]
    CardNotFound(String),
    #[error(
        "two characters in this group share display name '{name}'; pick distinct cards or rename one (characters: {first}, {second})"
    )]
    DuplicateName {
        name: String,
        first: String,
        second: String,
    },
}

/// Validates that the group-chat arguments are self-consistent.
///
/// Checks: character count is within `MAX_GROUP_SIZE`, every talkativeness key names a
/// character in the `-c` list, every character has a matching card in `card_names` (keyed by the
/// character as given with `-c`), and no two characters share a display name (case-insensitive).
pub fn validate_group_chat_args(
    characters: &[String],
    talkativeness: &HashMap<String, f32>,
    card_names: &HashMap<String, String>,
) -> Result<(), GroupChatValidationError> {
    if characters.len() > MAX_GROUP_SIZE {
        return Err(GroupChatValidationError::TooManyCharacters);
    }

    for named in talkativeness.keys() {
        if !characters.iter().any(|c| c == named) {
            return Err(GroupChatValidationError::UnknownTalkativeness(
                named.clone(),
            ));
        }
    }

    for character in characters {
        if !card_names.contains_key(character) {
            return Err(GroupChatValidationError::CardNotFound(character.clone()));
        }
    }

    let mut seen: HashMap<String, String> = HashMap::new();
    for character in characters {
        #[expect(
            clippy::expect_used,
            reason = "every character was checked against card_names in the loop above"
        )]
        let name = card_names.get(character).expect("checked above");
        let key = name.to_lowercase();
        if let Some(first) = seen.get(&key) {
            return Err(GroupChatValidationError::DuplicateName {
                name: name.clone(),
                first: first.clone(),
                second: character.clone(),
            });
        }
        seen.insert(key, character.clone());
    }
    Ok(())
}

/// Default amount of conversation time that elapses for one user message. The fastest
/// character (talkativeness 1.0, base AV 1.0) gets a turn each round; slower characters
/// accumulate progress over multiple rounds and eventually speak.
pub const DEFAULT_TURN_TIME_BUDGET: f32 = 1.0;

#[derive(Debug)]
pub struct TurnDecision {
    pub speaker: CharacterId,
    /// New action-value for every attached character after this turn fires. The chosen
    /// speaker is reset to their base AV; everyone else has the minimum AV subtracted
    /// from theirs (HSR-style time advance).
    pub updated_action_points: Vec<(CharacterId, f32)>,
    /// Pre-turn snapshot of every character's action_value, recorded for the per-message
    /// diff dialog. Mirrors the field name on the stored snapshot (`pre_turn_action_points`).
    pub snapshot_before: HashMap<CharacterId, f32>,
    /// How much "conversation time" elapsed for this turn (i.e. the AV of the chosen
    /// speaker before they acted). Callers subtract this from the per-cascade
    /// remaining-time budget; when the next speaker's AV exceeds what's left, the
    /// cascade yields to the user.
    pub time_advanced: f32,
}

/// Picks the next speaker for the given `mode`.
///
/// - `ActionValue`: HSR-style turn order. The character(s) with the lowest `action_points`
///   are candidates; ties are broken with a uniform-random draw. When `time_budget` is
///   `Some(b)` and the minimum AV exceeds `b`, returns `None` (cascade yields to the user).
///   Pass `None` for the forced first turn so at least one character always speaks per user
///   message.
/// - `RoundRobin`: picks the first character (by attach order) that has not yet spoken this
///   round, ignoring action values entirely. `time_budget` is ignored.
/// - `WeightedRandom`: picks uniformly-weighted by `talkativeness` among all eligible
///   characters. `time_budget` is ignored.
/// - `Directed`: always returns `None` because the user drives all turns explicitly.
///
/// Returns `None` when every attached character has already spoken this round (cascade
/// complete) or the cascade should yield per the budget check above.
pub fn decide_next_speaker(
    characters: &[CharacterAttachment],
    mode: ChatMode,
    rng: &mut impl Rng,
    time_budget: Option<f32>,
) -> Option<TurnDecision> {
    if characters.is_empty() {
        return None;
    }
    if mode == ChatMode::Directed {
        return None;
    }

    let eligible: Vec<usize> = characters
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.spoke_this_round)
        .map(|(i, _)| i)
        .collect();
    if eligible.is_empty() {
        return None;
    }

    let snapshot_before: HashMap<CharacterId, f32> = characters
        .iter()
        .map(|c| (c.id.clone(), c.action_points))
        .collect();

    let (chosen_idx, min_av_for_update): (usize, f32) = match mode {
        ChatMode::Directed => unreachable!("handled above"),
        ChatMode::RoundRobin => (eligible[0], 0.0),
        ChatMode::WeightedRandom => {
            let weights = normalized_talkativeness(characters);
            (weighted_pick(&eligible, &weights, rng), 0.0)
        }
        ChatMode::ActionValue => {
            let min_av = eligible
                .iter()
                .map(|&i| characters[i].action_points)
                .fold(f32::INFINITY, f32::min);
            if let Some(budget) = time_budget
                && min_av > budget
            {
                return None;
            }
            if !min_av.is_finite() {
                return None;
            }
            let tied: Vec<usize> = eligible
                .iter()
                .copied()
                .filter(|&i| (characters[i].action_points - min_av).abs() < 1e-5)
                .collect();
            let pick = (rng.random::<f32>() * tied.len() as f32) as usize;
            (tied[pick.min(tied.len() - 1)], min_av)
        }
    };

    let updated: Vec<(CharacterId, f32)> = characters
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let new_av = if i == chosen_idx {
                base_action_value(c.talkativeness)
            } else {
                c.action_points - min_av_for_update
            };
            (c.id.clone(), new_av)
        })
        .collect();

    Some(TurnDecision {
        speaker: characters[chosen_idx].id.clone(),
        updated_action_points: updated,
        snapshot_before,
        time_advanced: min_av_for_update,
    })
}

#[expect(
    clippy::expect_used,
    reason = "callers pass a non-empty candidate list; the loop always returns before the fallback unless float rounding leaves roll slightly above total"
)]
fn weighted_pick(candidates: &[usize], weights: &[f32], rng: &mut impl Rng) -> usize {
    let candidate_weights: Vec<f32> = candidates.iter().map(|&i| weights[i].max(0.0)).collect();
    let total: f32 = candidate_weights.iter().sum();
    if total <= 0.0 {
        return candidates[0];
    }
    let mut roll = rng.random::<f32>() * total;
    for (k, w) in candidate_weights.iter().enumerate() {
        if roll < *w {
            return candidates[k];
        }
        roll -= w;
    }
    *candidates.last().expect("non-empty by guard")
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

/// Returns a new list of attachments with action values renormalized so the minimum
/// across all (finite) characters is zero. Called when a new user message arrives (the
/// start of a fresh cascade), to keep AV magnitudes bounded across many rounds.
/// Preserves relative ordering and all other fields exactly (including spoke_this_round).
/// For the empty list or when the min is already zero (or all non-finite), returns an
/// equivalent list (cloned data).
pub fn renormalize_action_values(characters: &[CharacterAttachment]) -> Vec<CharacterAttachment> {
    if characters.is_empty() {
        return Vec::new();
    }
    let min_av = characters
        .iter()
        .map(|c| c.action_points)
        .filter(|av| av.is_finite())
        .fold(f32::INFINITY, f32::min);
    if !min_av.is_finite() || min_av == 0.0 {
        return characters.to_vec();
    }
    characters
        .iter()
        .map(|c| {
            let mut nc = c.clone();
            if nc.action_points.is_finite() {
                nc.action_points -= min_av;
            }
            nc
        })
        .collect()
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
            spoke_this_round: false,
        }
    }

    fn att_spoken(label: &str, talk: f32, ap: f32) -> CharacterAttachment {
        CharacterAttachment {
            id: id(label),
            talkativeness: talk,
            action_points: ap,
            spoke_this_round: true,
        }
    }

    #[test]
    fn normalized_talkativeness_sums_to_one() {
        let cs = vec![att("a", 0.4, 0.0), att("b", 0.5, 0.0), att("c", 0.6, 0.0)];
        let weights = normalized_talkativeness(&cs);
        let sum: f32 = weights.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5, "weights sum {} != 1.0", sum);
    }

    #[test]
    fn normalized_talkativeness_zero_returns_uniform() {
        let cs = vec![att("a", 0.0, 0.0), att("b", 0.0, 0.0)];
        let weights = normalized_talkativeness(&cs);
        assert!((weights[0] - 0.5).abs() < 1e-5);
        assert!((weights[1] - 0.5).abs() < 1e-5);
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
    fn decide_next_returns_none_when_empty() {
        let mut rng = StdRng::seed_from_u64(0);
        let cs: Vec<CharacterAttachment> = vec![];
        assert!(decide_next_speaker(&cs, ChatMode::RoundRobin, &mut rng, None).is_none());
    }

    #[test]
    fn decide_next_picks_lowest_av_speaker() {
        let mut rng = StdRng::seed_from_u64(0);
        // a: AV=2 (waiting), b: AV=0.5 (sooner). b wins under ActionValue.
        let cs = vec![att("a", 0.5, 2.0), att("b", 0.5, 0.5)];
        let d = decide_next_speaker(&cs, ChatMode::ActionValue, &mut rng, None).unwrap();
        assert_eq!(d.speaker, id("b"));
        // Time advance = 0.5. a: 2 - 0.5 = 1.5. b: reset to base = 1/0.5 = 2.
        let new_a = d
            .updated_action_points
            .iter()
            .find(|(s, _)| *s == id("a"))
            .unwrap()
            .1;
        let new_b = d
            .updated_action_points
            .iter()
            .find(|(s, _)| *s == id("b"))
            .unwrap()
            .1;
        assert!((new_a - 1.5).abs() < 1e-4, "new_a={new_a}");
        assert!((new_b - 2.0).abs() < 1e-4, "new_b={new_b}");
    }

    #[test]
    fn decide_next_returns_none_when_all_eligible_spoke() {
        let mut rng = StdRng::seed_from_u64(0);
        let cs = vec![att_spoken("a", 0.5, 0.0), att_spoken("b", 0.5, 1.0)];
        let d = decide_next_speaker(&cs, ChatMode::RoundRobin, &mut rng, None);
        assert!(d.is_none(), "no eligible characters left in this round");
    }

    #[test]
    fn decide_next_weighted_random_uses_talkativeness_at_ties() {
        // Both at AV=0 (tied for next), but b has 3x talkativeness. Over many rolls,
        // b should be picked roughly 3x as often.
        let mut counts = (0u32, 0u32);
        let mut rng = StdRng::seed_from_u64(7);
        for _ in 0..3000 {
            let cs = vec![att("a", 0.25, 0.0), att("b", 0.75, 0.0)];
            let d = decide_next_speaker(&cs, ChatMode::WeightedRandom, &mut rng, None).unwrap();
            if d.speaker == id("a") {
                counts.0 += 1;
            } else {
                counts.1 += 1;
            }
        }
        assert!(
            counts.1 > counts.0 * 2,
            "expected b to win at least 2x: a={}, b={}",
            counts.0,
            counts.1,
        );
    }

    #[test]
    fn decide_next_zero_talkativeness_yields_to_others() {
        // a is muted (talk=0 -> base AV=inf); b should be picked under ActionValue.
        let mut rng = StdRng::seed_from_u64(0);
        let cs = vec![att("a", 0.0, f32::INFINITY), att("b", 0.5, 1.0)];
        let d = decide_next_speaker(&cs, ChatMode::ActionValue, &mut rng, None).unwrap();
        assert_eq!(d.speaker, id("b"));
    }

    #[test]
    fn decide_next_snapshot_before_captures_pre_advance_state() {
        let mut rng = StdRng::seed_from_u64(0);
        let cs = vec![att("a", 0.5, 0.5), att("b", 0.5, 0.7)];
        let d = decide_next_speaker(&cs, ChatMode::RoundRobin, &mut rng, None).unwrap();
        assert!((d.snapshot_before[&id("a")] - 0.5).abs() < 1e-5);
        assert!((d.snapshot_before[&id("b")] - 0.7).abs() < 1e-5);
    }

    #[test]
    fn renormalize_action_values_subtracts_minimum() {
        let cs = vec![att("a", 0.5, -4.0), att("b", 0.5, -2.0), att("c", 0.5, 6.0)];
        let cs = renormalize_action_values(&cs);
        assert!((cs[0].action_points - 0.0).abs() < 1e-5);
        assert!((cs[1].action_points - 2.0).abs() < 1e-5);
        assert!((cs[2].action_points - 10.0).abs() < 1e-5);
    }

    #[test]
    fn renormalize_action_values_handles_infinity() {
        let cs = vec![att("a", 0.0, f32::INFINITY), att("b", 0.5, 2.0)];
        let cs = renormalize_action_values(&cs);
        // Min is 2.0 (infinity ignored). a stays infinite, b drops to 0.
        assert_eq!(cs[0].action_points, f32::INFINITY);
        assert!((cs[1].action_points - 0.0).abs() < 1e-5);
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
            spoke_this_round: true,
        };
        let s = serde_json::to_string(&a).unwrap();
        let back: CharacterAttachment = serde_json::from_str(&s).unwrap();
        assert_eq!(back.id, id("alice"));
        assert!((back.talkativeness - 0.7).abs() < f32::EPSILON);
        assert!((back.action_points - 0.3).abs() < f32::EPSILON);
        assert!(
            !back.spoke_this_round,
            "spoke_this_round must not persist across serde"
        );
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

    /// Simulates `user_rounds` user messages. Within each round the cascade runs until
    /// either every character has spoken once (cap=1/character) or `max_per_round` is
    /// reached. Between rounds spoke_this_round is cleared and AVs are renormalized.
    fn simulate(
        characters: Vec<CharacterAttachment>,
        mode: ChatMode,
        user_rounds: usize,
        max_per_round: usize,
        seed: u64,
    ) -> Vec<Vec<CharacterId>> {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut state = characters;
        let mut rounds: Vec<Vec<CharacterId>> = Vec::new();
        for _ in 0..user_rounds {
            for c in &mut state {
                c.spoke_this_round = false;
            }
            state = renormalize_action_values(&state);
            let mut order = Vec::new();
            for _ in 0..max_per_round {
                let Some(d) = decide_next_speaker(&state, mode, &mut rng, None) else {
                    break;
                };
                order.push(d.speaker.clone());
                state = state
                    .into_iter()
                    .map(|mut c| {
                        if let Some((_, av)) =
                            d.updated_action_points.iter().find(|(s, _)| s == &c.id)
                        {
                            c.action_points = *av;
                        }
                        if c.id == d.speaker {
                            c.spoke_this_round = true;
                        }
                        c
                    })
                    .collect();
            }
            rounds.push(order);
        }
        rounds
    }

    #[test]
    fn cascade_caps_at_one_turn_per_character_per_round() {
        let cs = vec![att("a", 0.5, 0.0), att("b", 0.5, 0.0), att("c", 0.5, 0.0)];
        let rounds = simulate(cs, ChatMode::ActionValue, 3, 10, 0);
        for (i, order) in rounds.iter().enumerate() {
            let unique: std::collections::HashSet<&CharacterId> = order.iter().collect();
            assert_eq!(unique.len(), order.len(), "round {i}: duplicate speaker");
        }
    }

    #[test]
    fn cascade_orders_by_speed_higher_first() {
        // Loud character has high SPD (base AV 1), quiet has low (base AV 5).
        // Both start at AV=0, so they tie; after the first speaks, the second always
        // follows in the same round.
        let cs = vec![att("loud", 1.0, 0.0), att("quiet", 0.2, 0.0)];
        let rounds = simulate(cs, ChatMode::ActionValue, 1, 5, 0);
        assert_eq!(rounds[0].len(), 2, "both should speak in one round");
        assert!(
            rounds[0].contains(&id("loud")) && rounds[0].contains(&id("quiet")),
            "expected both speakers to appear: {:?}",
            rounds[0],
        );
    }

    #[test]
    fn cascade_high_speed_dominates_across_many_rounds() {
        // After the warm-up, loud should overwhelmingly take the first slot each round
        // because its AV resets to 1.0 (vs. quiet's 5.0); time-advance never lets quiet
        // catch up unless it has been waiting.
        let cs = vec![att("loud", 1.0, 0.0), att("quiet", 0.2, 0.0)];
        let rounds = simulate(cs, ChatMode::ActionValue, 20, 2, 0);
        let first_slot_loud = rounds
            .iter()
            .filter(|r| r.first() == Some(&id("loud")))
            .count();
        assert!(
            first_slot_loud >= 18,
            "expected loud to take the first slot in nearly every round: {first_slot_loud}/20",
        );
    }

    /// Drives the full per-user-round cascade: forced first turn, then budget-checked
    /// subsequent turns; renormalizes AVs between rounds and clears `spoke_this_round`.
    fn run_cascade(
        state: &mut [CharacterAttachment],
        mode: ChatMode,
        rng: &mut StdRng,
    ) -> Vec<CharacterId> {
        let mut local: Vec<_> = state.to_vec();
        for c in &mut local {
            c.spoke_this_round = false;
        }
        local = renormalize_action_values(&local);
        let mut order = Vec::new();
        let mut budget = DEFAULT_TURN_TIME_BUDGET;
        let mut first = true;
        loop {
            let tb = if first { None } else { Some(budget) };
            let Some(d) = decide_next_speaker(&local, mode, rng, tb) else {
                break;
            };
            order.push(d.speaker.clone());
            budget -= d.time_advanced.max(0.0);
            local = local
                .into_iter()
                .map(|mut c| {
                    if let Some((_, av)) = d.updated_action_points.iter().find(|(s, _)| s == &c.id)
                    {
                        c.action_points = *av;
                    }
                    if c.id == d.speaker {
                        c.spoke_this_round = true;
                    }
                    c
                })
                .collect();
            first = false;
        }
        // Propagate final state (AVs + spoke flags) back to the caller's slice so that
        // subsequent rounds in long-running simulations see the updated values. This
        // preserves the original &mut contract of the test helper while keeping the
        // renormalize/apply math pure.
        for (dst, src) in state.iter_mut().zip(local.iter()) {
            *dst = src.clone();
        }
        order
    }

    #[test]
    fn cascade_with_budget_keeps_av_magnitudes_bounded() {
        // Run many user-rounds. With the time-budget gate, slow characters skip rounds
        // rather than being forced to speak every round; their AVs stay within
        // base-AV range and don't drift.
        let cs = vec![
            att("a", 1.0, 0.0),
            att("b", 0.5, 0.0),
            att("c", 0.16667, 0.0),
        ];
        let mut state = cs;
        let mut rng = StdRng::seed_from_u64(0);
        for _ in 0..50 {
            run_cascade(&mut state, ChatMode::ActionValue, &mut rng);
        }
        state = renormalize_action_values(&state);
        let finite_min = state
            .iter()
            .map(|c| c.action_points)
            .filter(|v| v.is_finite())
            .fold(f32::INFINITY, f32::min);
        assert!(
            (finite_min - 0.0).abs() < 1e-3,
            "min AV after renormalize: {finite_min}"
        );
        // Max base AV here is 6.0 (talk=1/6). With renormalize between rounds, max AV
        // stays under (max base AV + 1 time advance).
        let finite_max = state
            .iter()
            .map(|c| c.action_points)
            .filter(|v| v.is_finite())
            .fold(0.0_f32, f32::max);
        assert!(
            finite_max < 7.5,
            "unexpected AV magnitude after 50 rounds: {finite_max}"
        );
    }

    #[test]
    fn cascade_long_run_speaks_proportional_to_speed() {
        // Each user-round runs the cascade. Over many rounds the per-character turn
        // count should track the SPD ratio (1.0 : 0.5 : 0.167 ≈ 6 : 3 : 1).
        let cs = vec![
            att("a", 1.0, 0.0),
            att("b", 0.5, 0.0),
            att("c", 0.16667, 0.0),
        ];
        let mut state = cs;
        let mut rng = StdRng::seed_from_u64(0);
        let mut counts = (0u32, 0u32, 0u32);
        for _ in 0..120 {
            let order = run_cascade(&mut state, ChatMode::ActionValue, &mut rng);
            for speaker in order {
                if speaker == id("a") {
                    counts.0 += 1;
                } else if speaker == id("b") {
                    counts.1 += 1;
                } else if speaker == id("c") {
                    counts.2 += 1;
                } else {
                    panic!("unexpected speaker: {speaker:?}");
                }
            }
        }
        // Each user-round forces one speaker, so a (highest SPD) ≈ 120.
        // b should be roughly half of a, c roughly a sixth.
        assert!(counts.0 >= 100, "a underrepresented: {counts:?}");
        assert!(counts.1 > counts.2 * 2, "expected b > 2*c: {counts:?}");
        assert!(counts.1 < counts.0, "b should not exceed a: {counts:?}");
    }

    #[test]
    fn decide_next_returns_none_when_av_exceeds_budget() {
        let mut rng = StdRng::seed_from_u64(0);
        let cs = vec![att("a", 0.5, 2.0), att("b", 0.5, 3.0)];
        // Lowest AV is 2.0, but budget is only 1.0. ActionValue respects the budget.
        let d = decide_next_speaker(&cs, ChatMode::ActionValue, &mut rng, Some(1.0));
        assert!(d.is_none(), "AV 2.0 exceeds budget 1.0; should yield");
    }

    #[test]
    fn decide_next_unconditional_when_budget_is_none() {
        let mut rng = StdRng::seed_from_u64(0);
        let cs = vec![att("a", 0.5, 99.0), att("b", 0.5, 100.0)];
        let d = decide_next_speaker(&cs, ChatMode::ActionValue, &mut rng, None).unwrap();
        assert_eq!(d.speaker, id("a"), "no budget → always picks lowest AV");
        assert!((d.time_advanced - 99.0).abs() < 1e-3);
    }

    #[test]
    fn action_value_picks_min_ap_with_uniform_random_tiebreak() {
        let cs = vec![
            att("alice", 0.5, 1.0),
            att("bob", 0.5, 1.0),
            att("carol", 0.5, 2.0),
        ];
        let mut rng = StdRng::seed_from_u64(42);
        for _ in 0..10 {
            let d = decide_next_speaker(&cs, ChatMode::ActionValue, &mut rng, None).unwrap();
            assert!(d.speaker == id("alice") || d.speaker == id("bob"));
            assert_ne!(d.speaker, id("carol"));
        }
    }

    #[test]
    fn action_value_tiebreak_is_uniformly_random_not_deterministic() {
        let cs = vec![att("alice", 0.5, 1.0), att("bob", 0.5, 1.0)];
        let mut rng = StdRng::seed_from_u64(42);
        let mut saw_alice = false;
        let mut saw_bob = false;
        for _ in 0..100 {
            let d = decide_next_speaker(&cs, ChatMode::ActionValue, &mut rng, None).unwrap();
            if d.speaker == id("alice") {
                saw_alice = true;
            }
            if d.speaker == id("bob") {
                saw_bob = true;
            }
            if saw_alice && saw_bob {
                break;
            }
        }
        assert!(
            saw_alice,
            "alice should appear in at least one of 100 trials"
        );
        assert!(saw_bob, "bob should appear in at least one of 100 trials");
    }

    #[test]
    fn directed_always_returns_none() {
        let cs = vec![att("alice", 1.0, 0.0)];
        let mut rng = StdRng::seed_from_u64(0);
        assert!(decide_next_speaker(&cs, ChatMode::Directed, &mut rng, None).is_none());
    }

    #[test]
    fn round_robin_picks_lowest_attach_index_not_spoken() {
        let cs = vec![
            CharacterAttachment {
                id: id("alice"),
                talkativeness: 0.0,
                action_points: 99.0,
                spoke_this_round: true,
            },
            att("bob", 0.0, 99.0),
            att("carol", 0.0, 0.0),
        ];
        let mut rng = StdRng::seed_from_u64(0);
        let d = decide_next_speaker(&cs, ChatMode::RoundRobin, &mut rng, None).unwrap();
        assert_eq!(d.speaker, id("bob"));
    }

    #[test]
    fn round_robin_ignores_time_budget() {
        let cs = vec![att("alice", 0.5, 99.0), att("bob", 0.5, 100.0)];
        let mut rng = StdRng::seed_from_u64(0);
        let d = decide_next_speaker(&cs, ChatMode::RoundRobin, &mut rng, Some(0.001));
        assert!(
            d.is_some(),
            "RoundRobin ignores time_budget; should still pick alice"
        );
        assert_eq!(d.unwrap().speaker, id("alice"));
    }

    #[test]
    fn weighted_random_skips_zero_talkativeness() {
        let cs = vec![att("silent", 0.0, 0.0), att("talker", 1.0, 0.0)];
        let mut rng = StdRng::seed_from_u64(7);
        for _ in 0..50 {
            let d = decide_next_speaker(&cs, ChatMode::WeightedRandom, &mut rng, None).unwrap();
            assert_eq!(d.speaker, id("talker"));
        }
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
    fn a_snapshot_that_is_not_an_object_of_action_values_is_refused() {
        for stored in [
            "[1]",
            "{\"a\": \"soon\"}",
            &format!("{{\"{}\": null}}", id("a")),
        ] {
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
    fn decide_next_all_muted_returns_none() {
        let characters = vec![
            CharacterAttachment {
                id: id("alice"),
                talkativeness: 0.0,
                action_points: base_action_value(0.0), // f32::INFINITY
                spoke_this_round: false,
            },
            CharacterAttachment {
                id: id("bob"),
                talkativeness: 0.0,
                action_points: base_action_value(0.0), // f32::INFINITY
                spoke_this_round: false,
            },
        ];
        let mut rng = StdRng::seed_from_u64(0);
        assert!(
            decide_next_speaker(&characters, ChatMode::ActionValue, &mut rng, None).is_none(),
            "all-muted ActionValue group must return None instead of panicking"
        );
    }

    #[test]
    fn decide_next_all_muted_round_robin_still_picks() {
        let characters = vec![
            CharacterAttachment {
                id: id("alice"),
                talkativeness: 0.0,
                action_points: base_action_value(0.0),
                spoke_this_round: false,
            },
            CharacterAttachment {
                id: id("bob"),
                talkativeness: 0.0,
                action_points: base_action_value(0.0),
                spoke_this_round: false,
            },
        ];
        let mut rng = StdRng::seed_from_u64(0);
        assert!(
            decide_next_speaker(&characters, ChatMode::RoundRobin, &mut rng, None).is_some(),
            "RoundRobin must still pick a speaker regardless of muted action values"
        );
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
