use std::collections::VecDeque;

use sage_core::limits::{LIMITS, RETAINED_TOOL_OUTPUT_LINES};

const TRUNCATED_PREFIX: &str = "[output truncated] ";
/// Default head budget (`ToolExecution::output_head`: `SafeText<8192>`).
pub const HEAD_OUTPUT_BYTES: usize = 8 * 1024;
/// Default tail budget for `ToolCall::output_summary` (`SafeText<65536>`);
/// callers populating `ToolExecution::output_tail` (`SafeText<16384>`) pass a
/// ≤ 16 KiB `tail_bytes` cap.
pub const TAIL_OUTPUT_BYTES: usize = 56 * 1024;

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

/// Retains a UTF-8-safe head + tail slice of already-sanitized command output
/// with exact omitted byte and line counts (`head.len() + omitted_bytes + tail.len() == total_bytes`).
/// Never writes an in-text truncation prefix; callers render explicit metadata.
pub fn retain_head_tail(
    input: &str,
    head_bytes: usize,
    tail_bytes: usize,
    max_lines: usize,
) -> Option<HeadTailCommandOutput> {
    let total_bytes = input.len() as u64;
    let combined_cap = head_bytes.saturating_add(tail_bytes);
    let line_count = input.split_inclusive('\n').count();
    if input.len() <= combined_cap && line_count <= max_lines {
        let mut tail = String::new();
        tail.try_reserve_exact(input.len()).ok()?;
        tail.push_str(input);
        return Some(HeadTailCommandOutput {
            head: None,
            tail,
            truncated: false,
            total_bytes,
            omitted_bytes: 0,
            omitted_lines: 0,
        });
    }

    let head_line_cap = (max_lines / 4).max(1);
    let mut head_end = 0_usize;
    let mut head_lines = 0_usize;
    if head_bytes > 0 {
        for line in input.split_inclusive('\n') {
            if head_lines < head_line_cap && head_end.saturating_add(line.len()) <= head_bytes {
                head_end += line.len();
                head_lines += 1;
            } else {
                break;
            }
        }
        if head_end == 0 {
            head_end = prefix_end(input, head_bytes.min(input.len()));
            head_lines = usize::from(head_end > 0);
        }
    }

    let remainder = &input[head_end..];
    let tail_line_cap = max_lines.saturating_sub(head_lines).max(1);
    let mut tail_rel_start = remainder.len();
    let mut tail_len = 0_usize;
    let mut tail_lines = 0_usize;
    if tail_bytes > 0 && !remainder.is_empty() {
        for line in remainder.split_inclusive('\n').rev() {
            if tail_lines < tail_line_cap && tail_len.saturating_add(line.len()) <= tail_bytes {
                tail_len += line.len();
                tail_rel_start -= line.len();
                tail_lines += 1;
            } else {
                break;
            }
        }
        if tail_len == 0 {
            tail_rel_start = suffix_start(remainder, tail_bytes);
        }
    }

    let tail_start = head_end + tail_rel_start;
    let head_slice = &input[..head_end];
    let tail_slice = &input[tail_start..];
    let omitted_slice = &input[head_end..tail_start];
    let omitted_bytes = omitted_slice.len() as u64;
    let omitted_lines = omitted_slice.bytes().filter(|&b| b == b'\n').count() as u64;

    let head = if head_slice.is_empty() {
        None
    } else {
        let mut h = String::new();
        h.try_reserve_exact(head_slice.len()).ok()?;
        h.push_str(head_slice);
        Some(h)
    };
    let mut tail = String::new();
    tail.try_reserve_exact(tail_slice.len()).ok()?;
    tail.push_str(tail_slice);

    Some(HeadTailCommandOutput {
        head,
        tail,
        truncated: omitted_bytes > 0,
        total_bytes,
        omitted_bytes,
        omitted_lines,
    })
}

fn prefix_end(value: &str, maximum: usize) -> usize {
    let mut end = maximum.min(value.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn suffix_start(value: &str, maximum: usize) -> usize {
    let target = value.len().saturating_sub(maximum);
    value
        .char_indices()
        .find_map(|(index, _)| (index >= target).then_some(index))
        .unwrap_or(value.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_an_exact_byte_limit_without_a_marker() {
        let input = "a".repeat(LIMITS.wire.retained_tool_output_bytes as usize);
        let output = retain_command_output(&input).expect("retained output");
        assert_eq!(output.text, input);
        assert_eq!(output.display_text().as_deref(), Some(input.as_str()));
        assert!(!output.truncated);
    }

    #[test]
    fn marks_and_bounds_a_plus_one_byte_value() {
        let input = "a".repeat(LIMITS.wire.retained_tool_output_bytes as usize + 1);
        let output = retain_command_output(&input).expect("retained output");
        assert!(!output.text.starts_with(TRUNCATED_PREFIX));
        assert!(output.truncated);
        assert_eq!(
            output.text.len(),
            LIMITS.wire.retained_tool_output_bytes as usize
        );
        let display = output.display_text().expect("bounded display");
        assert!(display.starts_with(TRUNCATED_PREFIX));
        assert!(display.len() <= LIMITS.wire.retained_tool_output_bytes as usize);
    }

    #[test]
    fn preserves_200_lines_and_displays_at_most_200_after_201() {
        let exact = (0..RETAINED_TOOL_OUTPUT_LINES)
            .map(|index| format!("line-{index}\n"))
            .collect::<String>();
        let exact_output = retain_command_output(&exact).expect("retained output");
        assert_eq!(exact_output.text, exact);
        assert!(!exact_output.truncated);
        assert_eq!(
            exact_output.text.split_inclusive('\n').count(),
            RETAINED_TOOL_OUTPUT_LINES
        );

        let over = (0..=RETAINED_TOOL_OUTPUT_LINES)
            .map(|index| format!("line-{index}\n"))
            .collect::<String>();
        let over_output = retain_command_output(&over).expect("retained output");
        assert!(!over_output.text.starts_with(TRUNCATED_PREFIX));
        assert!(!over_output.text.contains("line-0\n"));
        assert!(over_output.text.contains("line-200\n"));
        let display = over_output.display_text().expect("bounded display");
        assert!(display.starts_with(TRUNCATED_PREFIX));
        assert_eq!(
            display.split_inclusive('\n').count(),
            RETAINED_TOOL_OUTPUT_LINES
        );
    }

    #[test]
    fn keeps_unicode_crlf_and_empty_output_valid() {
        let unicode = "😀".repeat(LIMITS.wire.retained_tool_output_bytes as usize);
        let unicode_output = retain_command_output(&unicode).expect("retained output");
        assert!(unicode_output.truncated);
        assert!(
            std::str::from_utf8(unicode_output.display_text().expect("display").as_bytes()).is_ok()
        );

        let crlf_output = retain_command_output("one\r\ntwo\r\n").expect("retained output");
        assert_eq!(crlf_output.text, "one\r\ntwo\r\n");
        assert!(!crlf_output.truncated);

        let empty_output = retain_command_output("").expect("retained output");
        assert_eq!(empty_output.text, "");
        assert!(!empty_output.truncated);
    }

    #[test]
    fn joins_multiple_blocks_without_inventing_a_separator() {
        let joined = join_command_output_blocks(["Bearer", " secret"]);
        assert_eq!(joined.as_deref(), Some("Bearer secret"));
    }

    #[test]
    fn retain_head_tail_preserves_5mb_head_tail_and_exact_omitted_counts() {
        let line_count = 65_000_usize;
        let mut input = String::with_capacity(line_count * 84);
        for idx in 0..line_count {
            use std::fmt::Write;
            let _ = writeln!(input, "line-{idx:05}: {}", "x".repeat(68));
        }
        assert!(input.len() > 5 * 1024 * 1024);

        let retained = retain_head_tail(
            &input,
            HEAD_OUTPUT_BYTES,
            TAIL_OUTPUT_BYTES,
            RETAINED_TOOL_OUTPUT_LINES,
        )
        .expect("head+tail output");
        assert!(retained.truncated);
        let head = retained.head.as_deref().expect("head retained");
        assert!(head.starts_with("line-00000:"));
        assert!(head.len() <= HEAD_OUTPUT_BYTES);
        assert!(retained.tail.ends_with(&format!(
            "line-{:05}: {}\n",
            line_count - 1,
            "x".repeat(68)
        )));
        assert!(retained.tail.len() <= TAIL_OUTPUT_BYTES);
        assert_eq!(
            head.len() as u64 + retained.omitted_bytes + retained.tail.len() as u64,
            retained.total_bytes
        );
        assert_eq!(retained.total_bytes, input.len() as u64);
        assert!(retained.omitted_lines > 60_000);
        assert!(!head.contains(TRUNCATED_PREFIX));
        assert!(!retained.tail.contains(TRUNCATED_PREFIX));
    }

    #[test]
    fn retain_head_tail_keeps_small_and_unicode_inputs_exact() {
        let small = "hello\nworld\n";
        let kept = retain_head_tail(small, HEAD_OUTPUT_BYTES, TAIL_OUTPUT_BYTES, 200).unwrap();
        assert!(!kept.truncated);
        assert_eq!(kept.head, None);
        assert_eq!(kept.tail, small);
        assert_eq!(kept.omitted_bytes, 0);
        assert_eq!(kept.omitted_lines, 0);

        let unicode = "🔥".repeat(25_000);
        let cut = retain_head_tail(&unicode, HEAD_OUTPUT_BYTES, TAIL_OUTPUT_BYTES, 200).unwrap();
        assert!(cut.truncated);
        let head = cut.head.as_deref().unwrap();
        assert!(head.len() <= HEAD_OUTPUT_BYTES);
        assert!(cut.tail.len() <= TAIL_OUTPUT_BYTES);
        assert_eq!(
            head.len() as u64 + cut.omitted_bytes + cut.tail.len() as u64,
            unicode.len() as u64
        );
    }
}
