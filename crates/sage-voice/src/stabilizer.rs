//! Word-level LocalAgreement prefix stabilization for live streaming dictation.
//!
//! Compares consecutive streaming decoder hypotheses on normalized word boundaries so
//! agreed prefix words lock immutably into `locked_words` while only the newest trailing
//! word(s) remain in the active unstable tail.

const ANCHOR_TIGHT_OFFSETS: [isize; 3] = [0, -1, 1];
const ANCHOR_WIDE_OFFSETS: [isize; 4] = [-2, 2, -3, 3];
const ANCHOR_ALL_OFFSETS: [isize; 7] = [0, -1, 1, -2, 2, -3, 3];

/// Word-level split of an active streaming partial hypothesis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StabilizedPartial {
    /// Complete current utterance hypothesis (monotonic composition of stable + unstable).
    pub full_text: String,
    /// Prefix words locked across consecutive decodes (rendered as confirmed text).
    pub stable_text: String,
    /// Active trailing words still subject to revision (rendered in active highlight).
    pub unstable_tail: String,
}

/// Stateful per-utterance LocalAgreement word stabilizer with an immutable locked prefix.
#[derive(Debug, Clone, Default)]
pub struct LocalAgreementStabilizer {
    locked_words: Vec<String>,
    prev_suffix: Vec<String>,
    aligned_prefix_len: usize,
}

impl LocalAgreementStabilizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets agreement state when an utterance finalizes or is sealed.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Incorporates a new full-utterance partial hypothesis and returns the stabilized split.
    ///
    /// Once a word is promoted into `locked_words`, it is never modified or removed by later
    /// hypotheses; incoming hypotheses are aligned against the locked tail to extract only
    /// the new suffix.
    pub fn update(&mut self, hypothesis: &str) -> StabilizedPartial {
        let curr_words: Vec<&str> = hypothesis.split_whitespace().collect();
        let (end, matched) =
            align_locked_prefix(&self.locked_words, self.aligned_prefix_len, &curr_words);
        let curr_suffix = &curr_words[end..];
        let agreed = self
            .prev_suffix
            .iter()
            .zip(curr_suffix)
            .take_while(|(a, b)| word_agrees(a, b))
            .count();
        // Never promote the very last word while still streaming so trailing punctuation
        // or acoustic revisions on the active word stay highlighted until followed or finalized.
        let promote = agreed.min(curr_suffix.len().saturating_sub(1));

        self.locked_words
            .extend(curr_suffix[..promote].iter().map(|w| (*w).to_owned()));
        if matched {
            self.aligned_prefix_len = end + promote;
        } else {
            self.aligned_prefix_len += promote;
        }

        let remaining = &curr_suffix[promote..];
        self.prev_suffix = remaining.iter().map(|w| (*w).to_owned()).collect();

        let stable_text = self.locked_words.join(" ");
        let unstable_tail = remaining.join(" ");
        let full_text = join_non_empty(&stable_text, &unstable_tail);
        StabilizedPartial {
            full_text,
            stable_text,
            unstable_tail,
        }
    }

    /// Finalizes the active utterance against `locked_words`, preserving every confirmed word
    /// verbatim and appending only the aligned final suffix, then resets state.
    pub fn finalize(&mut self, final_hypothesis: &str) -> String {
        let curr_words: Vec<&str> = final_hypothesis.split_whitespace().collect();
        let (end, _) =
            align_locked_prefix(&self.locked_words, self.aligned_prefix_len, &curr_words);
        let stable_text = self.locked_words.join(" ");
        let tail = curr_words[end..].join(" ");
        self.reset();
        join_non_empty(&stable_text, &tail)
    }
}

fn align_locked_prefix(locked: &[String], expected_end: usize, curr: &[&str]) -> (usize, bool) {
    let words = locked.len();
    if curr
        .get(..words)
        .is_some_and(|start| words_agree(locked, start))
    {
        return (words, true);
    }
    let anchored = |width: usize, offsets: &[isize]| {
        let anchor = &locked[words.checked_sub(width)?..];
        offsets
            .iter()
            .filter_map(|&delta| expected_end.checked_add_signed(delta))
            .find(|&end| {
                end.checked_sub(width)
                    .and_then(|start| curr.get(start..end))
                    .is_some_and(|found| words_agree(anchor, found))
            })
    };
    let word_before_last = || {
        let before = locked.get(words.checked_sub(2)?..words - 1)?;
        let found = curr.get(expected_end.checked_sub(2)?..expected_end)?;
        words_agree(before, &found[..1]).then_some(expected_end)
    };
    anchored(2, &ANCHOR_ALL_OFFSETS)
        .or_else(|| anchored(1, &ANCHOR_TIGHT_OFFSETS))
        .or_else(word_before_last)
        .or_else(|| anchored(1, &ANCHOR_WIDE_OFFSETS))
        .map_or((expected_end.min(curr.len()), false), |end| (end, true))
}

fn join_non_empty(left: &str, right: &str) -> String {
    format!("{left} {right}").trim().to_owned()
}

fn words_agree(a: &[String], b: &[&str]) -> bool {
    a.iter().zip(b).all(|(a, b)| word_agrees(a, b))
}

fn word_agrees(a: &str, b: &str) -> bool {
    bare_word(a).eq_ignore_ascii_case(bare_word(b))
}

fn bare_word(word: &str) -> &str {
    let bare = word.trim_matches(['.', ',', '!', '?', ';', ':', '"']);
    if bare.is_empty() { word } else { bare }
}
