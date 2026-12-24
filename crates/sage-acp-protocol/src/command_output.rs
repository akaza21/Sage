use std::collections::VecDeque;

use sage_core::limits::{LIMITS, RETAINED_TOOL_OUTPUT_LINES};

const TRUNCATED_PREFIX: &str = "[output truncated] ";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedCommandOutput {
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadTailCommandOutput {
    pub head: Option<String>,
    pub tail: String,
    pub truncated: bool,
    pub total_bytes: u64,
    pub omitted_bytes: u64,
    pub omitted_lines: u64,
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
    let mut lines = VecDeque::new();
    let mut bytes = 0_usize;
    let mut line_truncated = false;

    for line in input.split_inclusive('\n') {
        bytes = bytes.saturating_add(line.len());
        lines.push_back(line);
        if lines.len() > RETAINED_TOOL_OUTPUT_LINES
            && let Some(removed) = lines.pop_front()
        {
            bytes = bytes.saturating_sub(removed.len());
            line_truncated = true;
        }
    }

    let truncated = line_truncated || bytes > maximum;
    while bytes > maximum && lines.len() > 1 {
        if let Some(removed) = lines.pop_front() {
            bytes = bytes.saturating_sub(removed.len());
        }
    }

    let first_start = lines
        .front()
        .filter(|line| line.len() > maximum)
        .map(|line| suffix_start(line, maximum))
        .unwrap_or(0);
    let body_bytes = bytes.saturating_sub(first_start);
    let mut text = String::new();
    // `text` has exactly `body_bytes` bytes, so one fallible reservation makes
    // every following append allocation-free.
    text.try_reserve_exact(body_bytes).ok()?;
    for (index, line) in lines.into_iter().enumerate() {
        if index == 0 {
            text.push_str(&line[first_start..]);
        } else {
            text.push_str(line);
        }
    }

    Some(RetainedCommandOutput { text, truncated })
}

impl RetainedCommandOutput {
    pub fn display_text(&self) -> Option<String> {
        if !self.truncated {
            let mut display = String::new();
            display.try_reserve_exact(self.text.len()).ok()?;
            display.push_str(&self.text);
            return Some(display);
        }
        let maximum = LIMITS.wire.retained_tool_output_bytes as usize;
        let body_limit = maximum.checked_sub(TRUNCATED_PREFIX.len())?;
        let start = suffix_start(&self.text, body_limit);
        let body = &self.text[start..];
        let mut display = String::new();
        display
            .try_reserve_exact(TRUNCATED_PREFIX.len().checked_add(body.len())?)
            .ok()?;
        display.push_str(TRUNCATED_PREFIX);
        display.push_str(body);
        Some(display)
    }
}

fn suffix_start(value: &str, maximum: usize) -> usize {
    let target = value.len().saturating_sub(maximum);
    value
        .char_indices()
        .find_map(|(index, _)| (index >= target).then_some(index))
        .unwrap_or(value.len())
}
