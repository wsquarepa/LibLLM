//! Sampling parameter types and CLI override merging for the completions API.

use serde::{Deserialize, Serialize};
use uuid::{Uuid, uuid};

/// The built-in sampling preset that every new session links to.
pub const DEFAULT_SAMPLING_PRESET_ID: Uuid = uuid!("6df1ea60-a736-4bd7-8dcf-517de2fdca53");
/// The name that preset is seeded under.
pub const DEFAULT_SAMPLING_PRESET_NAME: &str = "Default";

/// A named sampling preset persisted under a stable identity.
#[derive(Debug, Clone, PartialEq)]
pub struct SamplingPreset {
    pub id: Uuid,
    pub name: String,
    pub params: SamplingParams,
}

/// Resolved sampling parameters sent to the completions API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamplingParams {
    pub temperature: f64,
    pub top_k: i64,
    pub top_p: f64,
    pub min_p: f64,
    pub repeat_last_n: i64,
    pub repeat_penalty: f64,
    pub max_tokens: i64,
}

impl Default for SamplingParams {
    fn default() -> Self {
        Self {
            temperature: 0.8,
            top_k: 40,
            top_p: 0.95,
            min_p: 0.05,
            repeat_last_n: 64,
            repeat_penalty: 1.0,
            max_tokens: -1,
        }
    }
}

/// Optional per-field overrides from CLI flags or config, merged onto `SamplingParams` defaults.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamplingOverrides {
    pub temperature: Option<f64>,
    pub top_k: Option<i64>,
    pub top_p: Option<f64>,
    pub min_p: Option<f64>,
    pub repeat_last_n: Option<i64>,
    pub repeat_penalty: Option<f64>,
    pub max_tokens: Option<i64>,
}

impl SamplingOverrides {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

impl SamplingParams {
    pub fn with_overrides(self, overrides: &SamplingOverrides) -> Self {
        Self {
            temperature: overrides.temperature.unwrap_or(self.temperature),
            top_k: overrides.top_k.unwrap_or(self.top_k),
            top_p: overrides.top_p.unwrap_or(self.top_p),
            min_p: overrides.min_p.unwrap_or(self.min_p),
            repeat_last_n: overrides.repeat_last_n.unwrap_or(self.repeat_last_n),
            repeat_penalty: overrides.repeat_penalty.unwrap_or(self.repeat_penalty),
            max_tokens: overrides.max_tokens.unwrap_or(self.max_tokens),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_override() {
        let params = SamplingParams::default();
        let overrides = SamplingOverrides {
            temperature: Some(0.5),
            top_k: Some(10),
            top_p: Some(0.8),
            min_p: Some(0.1),
            repeat_last_n: Some(32),
            repeat_penalty: Some(1.2),
            max_tokens: Some(512),
        };
        let result = params.with_overrides(&overrides);

        assert!((result.temperature - 0.5).abs() < f64::EPSILON);
        assert_eq!(result.top_k, 10);
        assert!((result.top_p - 0.8).abs() < f64::EPSILON);
        assert!((result.min_p - 0.1).abs() < f64::EPSILON);
        assert_eq!(result.repeat_last_n, 32);
        assert!((result.repeat_penalty - 1.2).abs() < f64::EPSILON);
        assert_eq!(result.max_tokens, 512);
    }

    #[test]
    fn partial_override() {
        let params = SamplingParams::default();
        let overrides = SamplingOverrides {
            temperature: Some(0.3),
            top_k: None,
            top_p: None,
            min_p: None,
            repeat_last_n: None,
            repeat_penalty: None,
            max_tokens: Some(256),
        };
        let result = params.with_overrides(&overrides);

        assert!((result.temperature - 0.3).abs() < f64::EPSILON);
        assert_eq!(result.top_k, 40);
        assert!((result.top_p - 0.95).abs() < f64::EPSILON);
        assert!((result.min_p - 0.05).abs() < f64::EPSILON);
        assert_eq!(result.repeat_last_n, 64);
        assert!((result.repeat_penalty - 1.0).abs() < f64::EPSILON);
        assert_eq!(result.max_tokens, 256);
    }
}
