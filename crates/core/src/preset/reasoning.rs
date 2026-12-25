use serde::{Deserialize, Serialize};

use super::Diagnostic;

const ONE_SIDED_WARNING: &str = "Thinking is recognised only with both Prefix and Suffix.";

/// A reasoning-mode wrapper that adds think-aloud prefix/suffix around assistant output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ReasoningPreset {
    pub name: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
}

impl ReasoningPreset {
    /// Whether a reply's thinking block can be recognised: both the prefix and the suffix hold
    /// something besides whitespace, as they are compared after trimming.
    pub fn splits_thoughts(&self) -> bool {
        !self.prefix.trim().is_empty() && !self.suffix.trim().is_empty()
    }

    /// A warning when exactly one of the prefix and the suffix is set, as no thinking block is
    /// then recognised. Neither set is Off, which is meant.
    pub(super) fn thinking_block_diagnostics(&self) -> Vec<Diagnostic> {
        let one_sided = self.prefix.trim().is_empty() != self.suffix.trim().is_empty();
        one_sided
            .then(|| Diagnostic::warning(ONE_SIDED_WARNING))
            .into_iter()
            .collect()
    }
}
