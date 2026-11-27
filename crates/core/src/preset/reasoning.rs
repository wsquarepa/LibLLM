use serde::{Deserialize, Serialize};

/// A reasoning-mode wrapper that adds think-aloud prefix/suffix around assistant output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ReasoningPreset {
    pub name: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    #[serde(default)]
    pub separator: String,
}

impl ReasoningPreset {
    pub fn apply_prefix(&self, prompt: &str) -> String {
        let mut prefixed = prompt.to_owned();
        prefixed.push_str(&self.prefix);
        prefixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_prefix_appends_reasoning_prefix() {
        let preset = ReasoningPreset {
            name: "DeepSeek".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
            separator: "\n\n".to_owned(),
        };

        assert_eq!(preset.apply_prefix("assistant:"), "assistant:<think>\n");
    }
}
