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
        self.locked_words.clear();
        self.prev_suffix.clear();
        self.aligned_prefix_len = 0;
    }

    /// Incorporates a new full-utterance partial hypothesis and returns the stabilized split.
    ///
    /// Once a word is promoted into `locked_words`, it is never modified or removed by later
    /// hypotheses; incoming hypotheses are aligned against the locked tail to extract only
    /// the new suffix.
    pub fn update(&mut self, hypothesis: &str) -> StabilizedPartial {
        let curr_words: Vec<&str> = hypothesis.split_whitespace().collect();
        if curr_words.is_empty() {
            self.prev_suffix.clear();
            let stable_text = self.locked_words.join(" ");
            return StabilizedPartial {
                full_text: stable_text.clone(),
                stable_text,
                unstable_tail: String::new(),
            };
        }

        let (end, matched) =
            align_locked_prefix(&self.locked_words, self.aligned_prefix_len, &curr_words);
        let curr_suffix = &curr_words[end..];
        let agreed = longest_common_word_prefix(&self.prev_suffix, curr_suffix);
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
        self.prev_suffix.clear();
        self.prev_suffix
            .extend(remaining.iter().map(|w| (*w).to_owned()));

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
        let suffix = if curr_words.is_empty() {
            &[][..]
        } else {
            let (end, _) =
                align_locked_prefix(&self.locked_words, self.aligned_prefix_len, &curr_words);
            &curr_words[end..]
        };
        let stable_text = self.locked_words.join(" ");
        let tail = suffix.join(" ");
        self.reset();
        join_non_empty(&stable_text, &tail)
    }
}

fn align_locked_prefix(locked: &[String], expected_end: usize, curr: &[&str]) -> (usize, bool) {
    let locked_len = locked.len();
    if locked_len == 0 {
        return (0, true);
    }
    if curr.len() >= locked_len && words_agree_slice(locked, &curr[..locked_len]) {
        return (locked_len, true);
    }
    if locked_len >= 2
        && let Some(end) = find_tail_anchor(
            &locked[locked_len - 2..],
            expected_end,
            curr,
            &ANCHOR_ALL_OFFSETS,
        )
    {
        return (end, true);
    }
    if let Some(end) = find_tail_anchor(
        &locked[locked_len - 1..],
        expected_end,
        curr,
        &ANCHOR_TIGHT_OFFSETS,
    ) {
        return (end, true);
    }
    if locked_len >= 2
        && expected_end >= 2
        && curr.len() >= expected_end
        && words_agree(&locked[locked_len - 2], curr[expected_end - 2])
    {
        return (expected_end, true);
    }
    if let Some(end) = find_tail_anchor(
        &locked[locked_len - 1..],
        expected_end,
        curr,
        &ANCHOR_WIDE_OFFSETS,
    ) {
        return (end, true);
    }
    (expected_end.min(curr.len()), false)
}

fn find_tail_anchor(
    anchor: &[String],
    expected_end: usize,
    curr: &[&str],
    offsets: &[isize],
) -> Option<usize> {
    let width = anchor.len();
    for &delta in offsets {
        let Some(end) = expected_end.checked_add_signed(delta) else {
            continue;
        };
        if end < width || end > curr.len() {
            continue;
        }
        if words_agree_slice(anchor, &curr[end - width..end]) {
            return Some(end);
        }
    }
    None
}

fn words_agree_slice(a: &[String], b: &[&str]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| words_agree(x, y))
}

fn join_non_empty(left: &str, right: &str) -> String {
    match (left.is_empty(), right.is_empty()) {
        (true, true) => String::new(),
        (false, true) => left.to_owned(),
        (true, false) => right.to_owned(),
        (false, false) => format!("{left} {right}"),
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
