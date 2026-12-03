//! The Server template match: the template-match probe asks the server for its Server template,
//! which is compared with every instruct preset, and the `server_template_match` setting decides
//! whether the outcome is offered, switched to, or never looked for.

use adamantine_core::config::{Config, ServerTemplateMatch};
use adamantine_core::preset::NamedPreset as _;
use adamantine_core::preset::matching::{MatchOutcome, pick_best_match, template_hash};
use adamantine_protocol::client::ApiClient;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

use crate::presets::PresetLibrary;

/// Decides when the template-match probe runs: at the first model the backend probe reports
/// after startup or a saved connection, and again whenever it reports a different model, which
/// is how a model swap behind the same URL is noticed.
#[derive(Debug, Default)]
pub struct MatchSchedule {
    matched_model: Option<String>,
}

impl MatchSchedule {
    /// A connection setting was saved: the next model reported is matched whatever its name.
    pub fn connection_changed(&mut self) {
        self.matched_model = None;
    }

    /// Records that the backend probe reported `model`. Returns whether the template-match probe
    /// should run for it.
    pub fn model_reported(&mut self, model: &str) -> bool {
        if self.matched_model.as_deref() == Some(model) {
            return false;
        }
        self.matched_model = Some(model.to_owned());
        true
    }
}

/// The template-match probe: the chat template the server reports for its loaded model. Under
/// [`ServerTemplateMatch::Never`] the server is not asked. `None` when it was not asked, or
/// reports no template (a missing props endpoint, an absent or empty `chat_template`, or a body
/// the client refuses), which is logged at debug level and shown nowhere.
pub async fn probe(client: &ApiClient, mode: ServerTemplateMatch) -> Option<String> {
    if mode == ServerTemplateMatch::Never {
        return None;
    }
    let template = client.fetch_server_chat_template().await;
    if template.is_none() {
        tracing::debug!(result = "no_template", "server_template.probe");
    }
    template
}

/// What the docked banner offers about the Server template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Suggestion {
    /// The template matches `preset` closely enough to switch without comparing.
    Confident { preset: Uuid, name: String },
    /// The template is closest to `preset`, `percent` similar (rounded down, 85 to 97).
    BestGuess {
        preset: Uuid,
        name: String,
        percent: u8,
    },
    /// No instruct preset comes close.
    NoMatch,
}

/// A suggestion about one Server template, made while `current` is the instruct preset in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateSuggestion {
    pub suggestion: Suggestion,
    /// The name of the instruct preset in use.
    pub current: String,
    /// What [`dismiss`] records, so the same template is not offered again.
    template_hash: String,
}

/// What to do about the Server template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateDecision {
    /// Nothing: the match is already in use, or the template was dismissed.
    Quiet,
    /// Offer the suggestion in a docked banner.
    Ask(TemplateSuggestion),
    /// Under [`ServerTemplateMatch::Always`], a confident match: make `preset` the instruct
    /// default and announce it.
    Switch { preset: Uuid, name: String },
}

/// Compares `server_template` with every instruct preset in `db`, the one `config` uses winning
/// a tie, and decides what `config`'s `server_template_match` does with the outcome. Under
/// Always a confident match is switched to even when its template was dismissed; a dismissal
/// only stops the banner. Under Never nothing is decided. Errors if the presets or the
/// dismissals cannot be read.
pub fn decide(db: &Database, config: &Config, server_template: &str) -> Result<TemplateDecision> {
    let mode = config.server_template_match;
    if mode == ServerTemplateMatch::Never {
        return Ok(TemplateDecision::Quiet);
    }
    let library = PresetLibrary::load(db)?;
    let current = library.instruct(config);
    let presets = library.instruct_rows();
    #[expect(
        clippy::expect_used,
        reason = "pick_best_match picks a match only from the presets it is given"
    )]
    let name_of = |id: Uuid| {
        presets
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.preset.name().to_owned())
            .expect("a match is one of the presets it was picked from")
    };
    let suggestion = match pick_best_match(server_template, presets, current.id) {
        MatchOutcome::Confident { preset, .. } | MatchOutcome::BestGuess { preset, .. }
            if preset == current.id =>
        {
            return Ok(TemplateDecision::Quiet);
        }
        MatchOutcome::Confident { preset, .. } if mode == ServerTemplateMatch::Always => {
            return Ok(TemplateDecision::Switch {
                preset,
                name: name_of(preset),
            });
        }
        MatchOutcome::Confident { preset, .. } => Suggestion::Confident {
            preset,
            name: name_of(preset),
        },
        MatchOutcome::BestGuess { preset, score } => Suggestion::BestGuess {
            preset,
            name: name_of(preset),
            percent: similarity_percent(score),
        },
        MatchOutcome::NoMatch { .. } => Suggestion::NoMatch,
    };
    let hash = template_hash(server_template);
    if db.is_template_dismissed(&hash)? {
        return Ok(TemplateDecision::Quiet);
    }
    Ok(TemplateDecision::Ask(TemplateSuggestion {
        suggestion,
        current: current.preset.name().to_owned(),
        template_hash: hash,
    }))
}

/// `score`, from 0 to 1, as a whole percentage rounded down, so a best guess never reads as the
/// 98% a confident match needs.
fn similarity_percent(score: f64) -> u8 {
    let percent = (score.clamp(0.0, 1.0) * 100.0).floor();
    // The clamp keeps it within 0..=100, which a u8 holds.
    percent as u8
}

/// Remembers the template `suggestion` is about, so it is not offered again.
pub fn dismiss(db: &Database, suggestion: &TemplateSuggestion) -> Result<()> {
    db.record_template_dismissal(&suggestion.template_hash)
}

/// Forgets every dismissed template. Returns how many there were.
pub fn forget_dismissals(db: &Database) -> Result<u64> {
    db.clear_dismissed_templates()
}

/// How many templates are dismissed.
pub fn dismissed_count(db: &Database) -> Result<u64> {
    db.count_dismissed_templates()
}
