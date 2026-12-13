//! Word-level LocalAgreement prefix stabilization for live streaming dictation.
//!
//! Compares consecutive streaming decoder hypotheses on normalized word boundaries so
//! agreed prefix words promote immediately to stable confirmed text while only the
//! newest trailing word(s) remain in the active unstable tail.

/// Word-level split of an active streaming partial hypothesis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StabilizedPartial {
    /// Complete current utterance hypothesis.
    pub full_text: String,
    /// Prefix words agreed across consecutive decodes (rendered as confirmed text).
    pub stable_text: String,
    /// Active trailing words still subject to revision (rendered in active highlight).
    pub unstable_tail: String,
}

/// Stateful per-utterance LocalAgreement word stabilizer.
#[derive(Debug, Clone, Default)]
pub struct LocalAgreementStabilizer {
    prev_words: Vec<String>,
    confirmed_len: usize,
}

impl LocalAgreementStabilizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets agreement state when an utterance finalizes or is sealed.
    pub fn reset(&mut self) {
        self.prev_words.clear();
        self.confirmed_len = 0;
    }

    /// Incorporates a new full-utterance partial hypothesis and returns the stabilized split.
    pub fn update(&mut self, hypothesis: &str) -> StabilizedPartial {
        let curr_words: Vec<&str> = hypothesis.split_whitespace().collect();
        if curr_words.is_empty() {
            return StabilizedPartial::default();
        }

        let agreed = longest_common_word_prefix(&self.prev_words, &curr_words);
        // Never promote the very last word while still streaming so trailing punctuation
        // or acoustic revisions on the active word stay highlighted until followed or finalized.
        let max_stable = curr_words.len().saturating_sub(1);
        let split = self.confirmed_len.max(agreed).min(max_stable);
        self.confirmed_len = split;

        self.prev_words.clear();
        self.prev_words
            .extend(curr_words.iter().map(|w| (*w).to_owned()));

        StabilizedPartial {
            full_text: curr_words.join(" "),
            stable_text: curr_words[..split].join(" "),
            unstable_tail: curr_words[split..].join(" "),
        }
    }
}

fn longest_common_word_prefix(prev: &[String], curr: &[&str]) -> usize {
    prev.iter()
        .zip(curr.iter())
        .take_while(|(a, b)| words_agree(a, b))
        .count()
}

fn words_agree(a: &str, b: &str) -> bool {
    let na = normalize_word(a);
    let nb = normalize_word(b);
    !na.is_empty() && na == nb
}

fn normalize_word(word: &str) -> String {
    let trimmed = word.trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '"'));
    let basis = if trimmed.is_empty() { word } else { trimmed };
    basis.to_ascii_lowercase()
}
