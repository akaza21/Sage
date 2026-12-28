//! Chat Markdown preprocessing (S-42 single-newline preservation, S-35 in-progress plan markers)
//! and structured Plan checklist detection for `SelectableMarkdown`.

use super::picture_links::name_pictures;

/// Plan step state parsed from a generated Plan markdown artifact (`- [x]`, `- [-]`, `- [!]`, `- [ ]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStepKind {
    Completed,
    InProgress,
    Failed,
    Pending,
}

/// Parsed Plan markdown document (`### Plan` followed solely by task lines).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPlanChecklist {
    pub heading: String,
    pub steps: Vec<(PlanStepKind, String)>,
}

/// Detects a pure Plan checklist markdown block (as emitted for Plan artifacts) so `SelectableMarkdown`
/// can render crisp semantic icons (including an in-progress dot/ring instead of literal `"[-]"`).
pub fn parse_plan_checklist_markdown(raw: &str) -> Option<ParsedPlanChecklist> {
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next()?;
    let heading = first
        .strip_prefix("### ")
        .or_else(|| first.strip_prefix("## "))
        .or_else(|| first.strip_prefix("# "))?
        .trim();
    if !heading.eq_ignore_ascii_case("plan") {
        return None;
    }
    let mut steps = Vec::new();
    for line in lines {
        let rest = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("+ "))?;
        let (kind, label) = if let Some(t) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            (PlanStepKind::Completed, t)
        } else if let Some(t) = rest.strip_prefix("[-] ") {
            (PlanStepKind::InProgress, t)
        } else if let Some(t) = rest.strip_prefix("[!] ") {
            (PlanStepKind::Failed, t)
        } else {
            let t = rest.strip_prefix("[ ] ")?;
            (PlanStepKind::Pending, t)
        };
        steps.push((kind, label.trim().to_owned()));
    }
    if steps.is_empty() {
        return None;
    }
    Some(ParsedPlanChecklist {
        heading: heading.to_owned(),
        steps,
    })
}

/// Escapes CommonMark inline punctuation so arbitrary plan titles and step labels
/// render as literal text instead of accidental emphasis, links, code spans, or HTML.
pub fn escape_markdown_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '|' | '#' | '!'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Formats a parsed Plan checklist into selectable Markdown using crisp Unicode status glyphs
/// (`✓`, `◉`, `✕`, `○`) so Plan messages render through `TextView` + `ActiveSelectionScope`
/// (preserving native drag-selection, Ctrl+C copy, Highlight-to-Annotate, and Find highlights).
pub fn format_plan_checklist_markdown(plan: &ParsedPlanChecklist) -> String {
    let mut out = format!("### {}\n\n", escape_markdown_inline(&plan.heading));
    let last_idx = plan.steps.len().saturating_sub(1);
    for (i, (kind, label)) in plan.steps.iter().enumerate() {
        let glyph = match kind {
            PlanStepKind::Completed => "✓",
            PlanStepKind::InProgress => "◉",
            PlanStepKind::Failed => "✕",
            PlanStepKind::Pending => "○",
        };
        let safe_label = escape_markdown_inline(label);
        if *kind == PlanStepKind::InProgress {
            out.push_str(&format!("{glyph} **{safe_label}**"));
        } else {
            out.push_str(&format!("{glyph} {safe_label}"));
        }
        if i < last_idx {
            out.push_str("  \n");
        }
    }
    out
}

/// Preprocesses chat/artifact Markdown before handing it to `gpui_component::TextView`:
/// - Formats pure Plan checklists with Unicode status glyphs (`✓`, `◉`, `✕`, `○`) so they stay
///   selectable inside `TextView` without leaking literal `"[-]"`.
/// - Converts single newlines (`\n`) inside normal prose paragraphs (and blockquotes) into
///   CommonMark hard line breaks (`"  \n"`) so line-separated prose like `"1\n2\n3"` renders on
///   separate lines instead of collapsing into spaces.
/// - Preserves fenced code blocks (` ``` ` / `~~~`), GFM tables, headings, lists, and thematic
///   breaks untouched.
/// - Replaces any standalone `- [-]` / `- [!]` task markers outside code fences with clean
///   semantic glyphs so literal `"[-]"` never leaks into rendered prose.
/// - Puts the name of each picture behind it as a link.
pub fn preprocess_chat_markdown(raw: &str) -> String {
    if let Some(plan) = parse_plan_checklist_markdown(raw) {
        return format_plan_checklist_markdown(&plan);
    }
    if !raw.contains('\n') && !["[-]", "[!]", "!["].iter().any(|mark| raw.contains(mark)) {
        return raw.to_owned();
    }
    let normalized = if raw.contains('\r') {
        raw.replace("\r\n", "\n")
    } else {
        raw.to_owned()
    };
    let lines: Vec<&str> = normalized.split('\n').collect();
    let has_trailing_nl = normalized.ends_with('\n');
    let count = if has_trailing_nl {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };

    let mut out = String::with_capacity(normalized.len() + count * 2);
    let mut fence: Option<(char, usize)> = None;
    let mut in_table = false;

    for i in 0..count {
        let line = lines[i];
        let trimmed_start = line.trim_start();

        if let Some((fchar, flen)) = fence {
            out.push_str(line);
            if i + 1 < count || has_trailing_nl {
                out.push('\n');
            }
            if is_closing_fence(trimmed_start, fchar, flen) {
                fence = None;
            }
            continue;
        }

        if let Some(opened) = parse_opening_fence(trimmed_start) {
            fence = Some(opened);
            in_table = false;
            out.push_str(line);
            if i + 1 < count || has_trailing_nl {
                out.push('\n');
            }
            continue;
        }

        let trimmed = line.trim();
        let next = if i + 1 < count {
            Some(lines[i + 1])
        } else {
            None
        };
        let next_trimmed = next.map(str::trim).unwrap_or("");

        // Track GFM tables: header row followed by delimiter row (`| --- |`), plus contiguous pipe rows.
        if !in_table && looks_like_table_row(trimmed) && is_table_delimiter(next_trimmed) {
            in_table = true;
        } else if in_table && !looks_like_table_row(trimmed) {
            in_table = false;
        }

        let rewritten = rewrite_nonstandard_task_marker(line).or_else(|| name_pictures(line));
        let cur = rewritten.as_deref().unwrap_or(line);
        out.push_str(cur);

        let needs_hard_break = !in_table
            && !trimmed.is_empty()
            && next.is_some()
            && !next_trimmed.is_empty()
            && should_break_after(trimmed, next_trimmed);

        if needs_hard_break && !cur.ends_with("  ") && !cur.ends_with('\\') {
            out.push_str("  ");
        }
        if i + 1 < count || has_trailing_nl {
            out.push('\n');
        }
    }
    out
}

/// A text that is still being written, without a last line of only `-` or `=`. Until more of it
/// arrives, such a line turns the text above it into a heading.
pub(super) fn without_unfinished_underline(text: &str) -> &str {
    let Some((above, last)) = text.rsplit_once('\n') else {
        return text;
    };
    let last = last.trim();
    let is_underline = !last.is_empty()
        && ['-', '=']
            .iter()
            .any(|mark| last.chars().all(|c| c == *mark));
    let has_text_above = above
        .lines()
        .last()
        .is_some_and(|line| !line.trim().is_empty());
    if is_underline && has_text_above {
        above
    } else {
        text
    }
}

fn rewrite_nonstandard_task_marker(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let indent = &line[..indent_len];
    let after_bullet = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    if let Some(rest) = after_bullet.strip_prefix("[-] ") {
        return Some(format!("{indent}◉ {rest}"));
    }
    if let Some(rest) = after_bullet.strip_prefix("[!] ") {
        return Some(format!("{indent}✕ {rest}"));
    }
    None
}

fn should_break_after(cur_trimmed: &str, next_trimmed: &str) -> bool {
    if is_block_opener_or_structural(cur_trimmed) {
        return false;
    }
    if is_block_opener_or_structural(next_trimmed) {
        return false;
    }
    if cur_trimmed.starts_with('>') {
        // Preserve single breaks inside multi-line blockquotes, except empty `>` separator lines.
        let cur_inner = cur_trimmed.trim_start_matches('>').trim();
        let next_inner = next_trimmed.trim_start_matches('>').trim();
        return next_trimmed.starts_with('>') && !cur_inner.is_empty() && !next_inner.is_empty();
    }
    if next_trimmed.starts_with('>') {
        return false;
    }
    true
}

fn is_block_opener_or_structural(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return true;
    }
    if parse_opening_fence(trimmed).is_some() {
        return true;
    }
    if is_atx_heading(trimmed) || is_thematic_or_setext(trimmed) || is_table_delimiter(trimmed) {
        return true;
    }
    if is_list_item(trimmed) {
        return true;
    }
    if trimmed.starts_with('<') && trimmed.ends_with('>') {
        return true;
    }
    false
}

pub(super) fn parse_opening_fence(trimmed_start: &str) -> Option<(char, usize)> {
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed_start.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed_start[count..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count))
}

pub(super) fn is_closing_fence(trimmed_start: &str, fchar: char, min_len: usize) -> bool {
    let count = trimmed_start.chars().take_while(|&c| c == fchar).count();
    count >= min_len && trimmed_start[count..].trim().is_empty()
}

fn is_atx_heading(trimmed: &str) -> bool {
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&hashes)
        && trimmed[hashes..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ' || c == '\t')
}

fn is_thematic_or_setext(trimmed: &str) -> bool {
    let non_space: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if non_space.len() < 3 {
        return false;
    }
    let first = non_space[0];
    matches!(first, '-' | '*' | '_' | '=') && non_space.iter().all(|&c| c == first)
}

fn is_list_item(trimmed: &str) -> bool {
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        return true;
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0
        && digits <= 9
        && trimmed
            .as_bytes()
            .get(digits)
            .is_some_and(|&b| b == b'.' || b == b')')
        && trimmed
            .as_bytes()
            .get(digits + 1)
            .is_some_and(|&b| b == b' ' || b == b'\t')
}

fn looks_like_table_row(trimmed: &str) -> bool {
    !trimmed.is_empty() && trimmed.contains('|')
}

fn is_table_delimiter(trimmed: &str) -> bool {
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}
