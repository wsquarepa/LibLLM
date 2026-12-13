//! What one `admc` run uses in place of the saved settings.

/// Flag values that apply to one run in place of the corresponding config fields.
#[derive(Clone, Default)]
pub struct CliOverrides {
    pub template: Option<String>,
    pub sampling: crate::sampling::SamplingOverrides,
    pub system_prompt: Option<String>,
    /// The name of the persona to use, matched case-insensitively.
    pub persona: Option<String>,
    pub characters: Vec<String>,
    pub chat_mode: Option<crate::group_chat::ChatMode>,
    pub scenario: Option<String>,
    pub talkativeness: std::collections::HashMap<String, f32>,
    pub author_note: Option<String>,
    pub author_note_depth: Option<u32>,
    pub author_note_at_top: Option<bool>,
    pub no_summarize: bool,
}
