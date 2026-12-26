use sage_core::limits::{LIMITS, RETAINED_TOOL_OUTPUT_LINES};

const TRUNCATED_PREFIX: &str = "[output truncated] ";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedCommandOutput {
    pub text: String,
    pub truncated: bool,
}

/// Callers must sanitize the joined value before retaining it: separate block
/// sanitization would lose token context such as `Bearer` followed by a value.
pub fn join_command_output_blocks<'a>(blocks: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let maximum = LIMITS.wire.frame_bytes as usize;
    let mut joined = String::new();
    for block in blocks {
        let required = joined.len().checked_add(block.len())?;
        if required > maximum {
            return None;
        }
        joined.try_reserve(block.len()).ok()?;
        joined.push_str(block);
    }
    Some(joined)
}

/// Retains a UTF-8-safe suffix of already-sanitized command output. The
/// marker-free representation lets future streaming append source text without
/// treating a display marker as source output.
pub fn retain_command_output(input: &str) -> Option<RetainedCommandOutput> {
    let maximum = LIMITS.wire.retained_tool_output_bytes as usize;
    let line_starts = || {
        let after_breaks = input.rmatch_indices('\n').map(|(index, _)| index + 1);
        after_breaks.filter(|start| *start < input.len()).chain([0])
    };
    let fits = |start: &usize| input.len() - start <= maximum;
    let mut start = line_starts()
        .nth(RETAINED_TOOL_OUTPUT_LINES - 1)
        .unwrap_or(0);
    if !fits(&start) {
        start = line_starts()
            .take_while(fits)
            .last()
            .unwrap_or_else(|| suffix_start(input, maximum));
    }
    Some(RetainedCommandOutput {
        text: joined("", &input[start..])?,
        truncated: start > 0,
    })
}

impl RetainedCommandOutput {
    pub fn display_text(&self) -> Option<String> {
        if !self.truncated {
            return joined("", &self.text);
        }
        let maximum = LIMITS.wire.retained_tool_output_bytes as usize;
        let body_limit = maximum.checked_sub(TRUNCATED_PREFIX.len())?;
        let start = suffix_start(&self.text, body_limit);
        joined(TRUNCATED_PREFIX, &self.text[start..])
    }
}

fn joined(prefix: &str, body: &str) -> Option<String> {
    let mut text = String::new();
    text.try_reserve_exact(prefix.len().checked_add(body.len())?)
        .ok()?;
    text.push_str(prefix);
    text.push_str(body);
    Some(text)
}

fn suffix_start(value: &str, maximum: usize) -> usize {
    let target = value.len().saturating_sub(maximum);
    (target..value.len())
        .find(|index| value.is_char_boundary(*index))
        .unwrap_or(value.len())
}
