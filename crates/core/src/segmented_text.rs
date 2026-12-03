//! Prompt text that remembers which of its parts a preset contributed, so the turn prompt
//! preview can tint template text apart from message and card content. Each render step marks
//! what it writes as it writes it; nothing is recovered afterwards by matching text.

use std::fmt;

/// Who wrote a part of a prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contributor {
    /// A preset: an instruct sequence, suffix or separator, a story-string literal, or the
    /// reasoning prefix.
    Preset,
    /// Everything else: messages, the system prompt, card and persona fields, World book entries
    /// and author's notes.
    Content,
}

/// A run of prompt text written by one contributor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub contributor: Contributor,
    pub text: String,
}

/// Text as a sequence of [`Segment`]s. Empty segments are never kept, and two neighbours never
/// share a contributor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SegmentedText(Vec<Segment>);

impl SegmentedText {
    /// `text` written wholly by `Contributor::Content`.
    pub fn content(text: &str) -> Self {
        let mut segmented = Self::default();
        segmented.push_content(text);
        segmented
    }

    pub fn segments(&self) -> &[Segment] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Appends `text` as `contributor`'s, joining the last segment when that is theirs too.
    pub fn push(&mut self, contributor: Contributor, text: &str) {
        if text.is_empty() {
            return;
        }
        match self.0.last_mut() {
            Some(last) if last.contributor == contributor => last.text.push_str(text),
            _ => self.0.push(Segment {
                contributor,
                text: text.to_owned(),
            }),
        }
    }

    pub fn push_preset(&mut self, text: &str) {
        self.push(Contributor::Preset, text);
    }

    pub fn push_content(&mut self, text: &str) {
        self.push(Contributor::Content, text);
    }

    /// Appends every segment of `other`, keeping who wrote each.
    pub fn extend(&mut self, other: &Self) {
        for segment in &other.0 {
            self.push(segment.contributor, &segment.text);
        }
    }

    /// Removes the whitespace at the end, across as many segments as it spans.
    pub fn trim_end(&mut self) {
        while let Some(last) = self.0.last_mut() {
            let kept = last.text.trim_end().len();
            if kept > 0 {
                last.text.truncate(kept);
                return;
            }
            self.0.pop();
        }
    }

    /// Each segment's text replaced by `f` of it, keeping who wrote it. A substitution that spans
    /// two segments is not seen, which only text built to straddle a preset's literal and a
    /// card's field could do.
    pub fn map_text(&self, f: impl Fn(&str) -> String) -> Self {
        let mut mapped = Self::default();
        for segment in &self.0 {
            mapped.push(segment.contributor, &f(&segment.text));
        }
        mapped
    }
}

impl fmt::Display for SegmentedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|segment| f.write_str(&segment.text))
    }
}
